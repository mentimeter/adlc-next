# adlc-next: the contract

This document is the specification of `adlc-next`. The code and the conformance tests in `conformance/` are written
against it. It is for engineers who want the exact rules. For a plain overview, read [how it works](how-it-works.md).

The contract also describes designed behaviour that the binary does not have yet. Each such rule starts with
"Not built yet". When the code and an unmarked rule disagree, report it as a bug.

## 1. Words

| Word | Meaning |
|---|---|
| Core | The `adlc-next` binary. It owns the workflow, the rules and every check. |
| Adapter | The small files that connect one agent harness to the core: a shim and the command text. |
| Run | One change, from request to reviewed pull request. A run has one ticket and one spec. |
| Eval run | A run with a process-owned simulated owner, not a person's approval (§7.5). Its evidence is always marked. It never certifies a real change. |
| Existing work | Committed branch work that no run has checked. Its run starts with or without a request. It proves tests against the merge-base, not their order of writing. |
| Step | One unit of work that the core hands to the agent. The core checks it before the next step. |
| Signal | A fact about a change that adds steps to its run. For example, the change touches sensitive code. |
| Statement | A small signed record that one step ran on one change, with its result. |
| Certificate | The chain of statements for a run. The pull request gate verifies it. |
| Pack | A folder of data that teaches the core one language (language pack) or one set of rules (rule pack). |
| Policy | An organisation's settings. It can set a value and lock it. |

## 2. What lives where

| Thing | Place | In the commit? |
|---|---|---|
| Ticket and spec of a run | `.adlc/changes/<id>/ticket.json` and `spec.md`, one folder per change | Yes |
| Repository settings | `.adlc/config.json` | Yes, optional |
| Team rules | `REVIEW.md` in any directory. Checks in `.adlc/config.json` | Yes |
| Adapter | A user-level plugin by default. A repository copy is optional | Optional |
| Statements and raw evidence | Git refs under `refs/adlc/` | No |
| State of a run in progress | `<git dir>/adlc-next/`, copied to a ref on push | No |
| Personal settings | `~/.config/adlc/settings.json` | No |
| Organisation policy | A file the organisation publishes (§12) | No |

A change with no signal adds nothing to the commit.

## 3. The ticket

The ticket holds the machine data of a run, so that the spec stays clean prose. It is JSON, validated against a
published JSON Schema.

```json
{
  "schema": "adlc.ticket/1",
  "id": "T-01M9ZK3V7Q4X8N2B6D0R5WJ1YH",
  "title": "Keep line breaks in small text",
  "request": { "text": "…", "source": { "kind": "issue", "ref": "…" } },
  "scope": ["src/slides/**"],
  "signals": [
    { "id": "behavior-change", "from": "request", "reason": "changes how text is rendered" }
  ],
  "steps": ["plan", "test-first", "build", "static-checks", "mutation", "review", "pull-request"],
  "size": "standard",
  "decisions": [
    { "id": "D1", "question": "…", "answer": "…", "by": "owner", "specSection": "Done when" }
  ],
  "tests": { "required": true, "skipReason": null },
  "links": { "issue": "…", "stack": { "parent": null } }
}
```

#### Fields

- `id` is `T-` plus a ULID.
- `signals` records each signal, where it came from and why. Every run keeps this record for later study.
  - `from` is `request`, `diff`, `repo-config`, `ci`, `chain` or `branch`.
  - `branch` records the core's `existing-work` signal.
- `steps` lists the steps that the signals switched on.
- `judge` is `unavailable` when `start` needed a judgment and no judge existed (§5). The core writes it once. A
  planner cannot set it or remove it.
- `retractions` lists the judgment signals that the planner retracted, each with its reason (§5, "Retracting a
  judgment signal"). The planner writes it.
- `size` is an internal summary for metrics: `small`, `standard` or `deep`. The core shows people the steps and the
  reasons, not the size.
- `decisions` holds each owner question with the recorded answer, word for word.
  - Each decision names the spec section that the answer changed. Otherwise `specSection` is `null`, with
    `"noChange": true`. Planning cannot finish while an answer has neither.
  - When the owner picks a planner option by its number, the answer is that option's text, byte for byte. The run
    state keeps the owner's words as the answer's `reply` (§7.2).
  - `by` is `owner`, `away`, `eval` or `policy`.
  - `away` records a recommendation taken under the personal setting `owner.away` (§7.2).
  - `eval` records a process-owned simulated answer (§7.5).
  - `policy` records a recommendation that the human gate policy took (§12).
- `tests.skipReason` is filled when no failing test is required. Examples: styling, copy, config, a dependency bump,
  generated files.
- The ticket holds no approvals, results or timings. They are statements (§9).

#### The request source

- In a new-work ticket, the core records the first issue named in the request as
  `request.source: {"kind":"issue","ref":"<owner>/<repo>#<N>"}`. If the repository is unknown, the ref is `#<N>`.
- When the repository is known, the core sets `links.issue` to the issue URL.
- The core keeps both fields even if the read of the issue fails.
- A plain request uses `kind: "text"`.
- A run for existing work also reads named issues, but keeps `kind: "existing-work"`.

#### The stack parent

A stacked run starts on a branch that already carries another run's committed ticket. That other run is the parent.

- At `start` of a new-work run, the core reads the tickets that the commits between the run base and the starting
  commit add or change. It leaves out the run's own ticket.
- With one such ticket, the core records its run id as the stack parent.
- With several, the parent is the one ticket that no other carried ticket names in `links.stack.parent`. Without
  exactly one such ticket, the parent is `null`.
- The core writes the parent into `links.stack.parent` each time it rewrites the run fields. A planner's value is
  replaced.
- A run for existing work keeps `links.stack.parent: null`.

#### Existing work in the ticket

A run for existing work uses `request.source.kind: "existing-work"`.

- With `start <request>`, the core first checks whether the request is about the commits (§7.2). For related work,
  it keeps the owner's request and selects intent source `request`. It asks no later intent question.
- Without a request, the core writes this request text: "Check the `<N>` commits on this branch that no run has
  checked."
- `D1` is reserved for the intent answer, with `specSection: "Intent"`. Planner questions start at `D2`.

The optional `existingWork` object in `adlc.ticket/1` belongs to the core. It holds:

| Field | Content |
|---|---|
| `base` | The single merge-base `B` |
| `baseRef` | The ref of `B`: `refs/remotes/origin/HEAD` |
| `head` | HEAD at start, `H` |
| `patchId` | The patch id of `B..H`, as for a statement subject (§9.2) |
| `commitCount` | The full count of commits |
| `commits` | Up to 50 `{sha, subject}` entries, oldest first |
| `owner` | `kind`, `head` and `readAt`, plus the read in §7.2 |
| `intent` | `{source: "pull-request"}`, `{source: "commits"}`, `{source: "answer", decision: "D1"}` or `{source: "request"}` |

Rules for these fields:

- Object ids are lowercase hexadecimal, 40 or 64 characters.
- The core scrubs each commit subject, strips control characters and cuts the subject at 120 characters.
- Owner kind `pr-approvers` has `pullRequest` (`number`, `url`, `headSha`, `draft`), `approvers`, `staleApprovers`
  and `changesRequested`.
- Each review entry is `{login, reviewId, commit}`.
- Each review list holds at most 20 entries and has a full count: `approverCount`, `staleApproverCount` or
  `changesRequestedCount`.
- Owner kind `runner` has `reason` and no `approvers`. It may keep the pull request and the other review lists.
- The ticket stores no runner name. The statements name their signer.
- Commit counts and review ids are positive integers. Review-list counts may be zero.
- A login has at most 39 characters. `readAt` has at most 40 characters. The pull request URL has at most 2,048.
- The published ticket schema defines the shape.
- The planner cannot add, change or remove `existingWork`. The core restores its own value before it checks the draft.

The [ticket scenarios](../crates/adlc-ticket/tests/existing_work.rs) pin its shape and approval binding.

#### The ticket seal

The core seals the **whole** `.adlc/changes/{run}/ticket.json`, also before `test-first` or `base-proof`.

- Every step check outside planning requires the ticket bytes to match the last core seal.
- After approval, the core refuses an edit to scope, title, request, decisions or run fields. The next action is to
  restore the ticket.
- `test-first` cannot adopt that edit as its initial freeze.

The planner may write the ticket only in:

- `plan`;
- `questions`;
- a `plan-approval` change that the core dispatches after the owner supplied the requested change.

The core re-seals those drafts. A new approval request or the owner's approval closes that permission to write. An
invalid draft gets normal schema or planning feedback, not a request to restart the run.

No other step may change the ticket directly.

After `test-first` or `base-proof` accepts the run, the ticket joins the whole-file freeze with the tests and the
repository config. Skip preparation freezes it too. This includes a run that goes to `build` without `test-first`.

After that boundary, neither the core nor a planner may rewrite the ticket. Later requirements live in run signals and
statements.

During planning, the core records a ticket digest after each accepted draft and after each of its own writes. Its own
writes include recording owner answers and updating run fields.

- Before a core write, the core verifies the previous seal against the bytes it reads. A mismatch leaves the ticket
  unchanged.
- This also applies after the core accepts an authorized planner draft.
- The core seals the whole result. It never blesses an edit made outside that writing phase.
- Run-field updates happen only in `plan`, `questions` and the initial `plan-approval`, before any checked step.

## 4. The spec

A spec is Markdown prose with no ids in it. A `---` line splits it into two parts:

- **Above the line:** what the change does, for anyone who uses it. A product manager or a designer reads this part,
  approves it and trusts the rest. It uses plain words. It has no paths, code or commands. The exceptions are test
  paths in `Changed tests` and `Outside states`.
- **Below the line:** the Appendix, for engineers. It says how the change is built and how it is checked.

| Heading | Content | Covered by the approval |
|---|---|---|
| `# <title>` | One line | No |
| `## Intent` | Why, and the outcome, in a few sentences | **Yes** |
| `## Done when` | Plain outcomes, one per item. An indented line continues the item above it | **Yes** |
| `## Behavior choices` | Optional. One list item per choice that someone who uses the change can see | **Yes** |
| `## Out of scope` | What someone might assume this change does, and it does not. One list item per exclusion. May be empty | **Yes** |
| `## Known gaps` | Required only for existing work. What the intent asks for, the commits lack, and nobody builds in this run. `None.` is valid | **Yes** |
| `## Changed tests` | Optional. One ``- `<test file>`: <why it changes>`` line per changed or removed existing test file, with optional indented list items | **Yes** |
| `## Outside states` | Optional. One line per state of an outside dependency that the changed code can reach | **Yes** |
| `---` | A line with only `---`, with a blank line above it | — |
| `## Appendix` | The parts below, in this order | No |
| `### Links` | Optional. One line per listed link, with its status (see Linked material in §7.2) | No |
| `### Changes` | Optional. The files touched and the mechanism | No |
| `### Implementation choices` | Optional. One line per choice that only the code shows | No |
| `### Test plan` | Optional. The tests to write, with each new test file as ``Test: `<path>` `` (see New test files). The CI step that installs each outside tool. A skip when the tool is missing outside CI, and a failure when it is missing in CI. The edge values that filters must reject | No |
| `### Checks` | Last. One ``Check N: `<command>` `` or ``- Check N: `<command>` `` line for each done-when line | No |

#### Checks that repeat the test command

At `plan`, `questions` and `plan-approval`, the core refuses a check when all its words are words of `test.command` or
of a `test.scopes` command. Leading `NAME=value` words do not count. Build already runs the test command, so such a
check would likely run the same tests again.

- The rule compares words only. So it also refuses a check that drops a file or a package.
- It does not catch extra words such as `-- --nocapture`.
- When the core cannot read the test config, it skips this rule. `build` refuses that config.

#### Checks that only prove absence

At the same steps, the core refuses a check that only proves something is absent. The exception: another check in the
spec is not absence-only.

Such a check passes whether or not the behavior that stays still works. So the spec needs an outcome for that behavior,
with a check that runs it.

The rule reads the words after leading `NAME=value` words. It knows these forms:

- `grep`, `egrep`, `fgrep`, `git grep`, `ag` or `ack` with `-L`, `-v`, `--files-without-match`,
  `--files-without-matches` or `--invert-match`. `-L` and `-v` also count inside a group of short flags, such as
  `-rL`.
- `rg` with `--files-without-match`, `-v` or `--invert-match`. `-v` also counts inside a group of short flags.
- `test` or `[` with `!`.
- `sh`, `bash`, `zsh` or `dash` with `-c` and a script that is one of these:
  - one of the forms above;
  - a search or `test` after a leading `!`;
  - a search or `test` before a final `&& exit 1` or `&& false`. The rule ignores a trailing `;` and spaces.

The rule does not recognize other ways to prove absence, such as a repository script.

The refusal names the check and says: "Check N only proves that something is gone. Add a Done-when outcome for the
behavior that stays, with a check that runs it." The planner brief says the same.

#### Docs changes

Docs changes need no test. The planner brief says not to test the wording of docs text. So a spec lists a docs change
without a Done-when check of its wording.

The `tests` reviewer flags a new test that only checks docs or copy text.

#### How the core splits a check

A check runs without a shell. The core splits it into words with POSIX shell quoting rules:

- Single quotes keep their contents literal.
- Double quotes keep their contents literal, but refuse `$`, a backtick and `\`.
- Parts next to each other join into one word.
- `""` is an empty word.
- Unquoted `[` and `]` pass as written. The core never expands file names.
- A leading `NAME=value` sets an environment variable only when `NAME=` is unquoted.

The core refuses a check that has:

- outside quotes, any of `|`, `&`, `;`, `<`, `>`, `(`, `)`, `$`, a backtick, `\`, `*`, `?` or `~`;
- a line break anywhere, even inside quotes;
- an unclosed quote;
- a word that starts with an unquoted `#`.

`plan`, `questions` and `plan-approval` refuse these checks. `build` refuses them too, before any command runs.

#### The shape of a spec

- Only blank lines may sit between the `---` line and `## Appendix`.
- The core reads `Check N:` lines only under `### Checks`. See [Check lines](#check-lines).
- A heading or a `---` line inside a code fence is prose.
- The core refuses any other shape. The refusal names the fix.
- The core also refuses the older shape, with `## Behavior` and no `---` line.

In `## Done when`, the core finds outcomes this way:

- A line that starts at the left edge starts an outcome, with or without a list marker.
- A line that starts with a space or a tab belongs to the outcome above it. So a wrapped outcome, a nested list or an
  indented fence is one outcome.
- Blank lines do not end an outcome.
- Outcomes are numbered in order. Outcome N needs exactly one `Check N:`.
- A refusal quotes the whole outcome, names the line it starts on and shows the check form for that outcome.

#### Check lines

Under `### Checks`, a check line ties one command to one Done-when outcome. Any other line there is prose.

After the core trims spaces at both ends, a check line has these parts, in this order:

1. An optional `- `.
2. `Check`, one space, the outcome number N in digits, and `:`.
3. Optional spaces, then the command in one pair of backticks. Nothing follows the closing backtick.

The core reads a line as prose, not as a check line, when:

- the command holds a backtick;
- text follows the closing backtick;
- the line has another list marker, such as `* `, or no `:` after the number;
- `Check` is not written with a capital `C`;
- the line is inside a code fence.

Check lines may come in any order, and prose may sit between them. An outcome whose check line is missing or
repeated is refused, as [The shape of a spec](#the-shape-of-a-spec) says.
[`check-lines.jsonl`](../conformance/vectors/planning/check-lines.jsonl) holds the cases.

#### Readability of the approved text

The text above `---` must be easy to scan. At `plan`, `questions` and `plan-approval`, the core refuses it when a part
is longer than its refusal limit. Each limit is the target plus a margin of about 10%:

| Part | Target | Refused above |
|---|---|---|
| A sentence | 25 words | 27 words |
| A paragraph | 50 words | 55 words |
| A list item, with its indented continuation lines | 40 words | 44 words |

The core also refuses a parenthetical that lists three or more items, separated by commas or semicolons. Write them as
a sub-list instead.

The core counts this way:

- A word is a run of non-space characters. So a code span or a link counts as its words. A list marker is not a word.
- A sentence ends at `.`, `?` or `!` before a space or the end of the text. The exceptions are `e.g.`, `i.e.` and
  `vs.`.
- Each heading, list item and blank line also ends a sentence.
- Code fences, tables and headings are not counted.
- In a run for existing work, quoted owner text in `## Intent` is exempt. Quoted text is lines that start with `>`.

The refusal names the section and line, and quotes the first words. It names the target, not the word count. It
names the fix: split the sentence, the paragraph or the list item, or move the items into a sub-list.

The rule runs only at those three steps. It does not run for a covered plan that the owner's approval already covers.
Later steps, approval digests and the gate do not apply it, so existing approvals stay valid.

[The planning vectors](../conformance/vectors/planning/spec-readability.jsonl) pin each limit and the exemption.

The planner brief asks for:

- an Intent shaped as an outcome sentence with the issue link, if any;
- the reason as 2 to 4 bullets;
- one boundary line;
- Done-when outcomes whose first line reads alone.

Each planner brief states the targets of this table and of "Length of the approved text", not the refusal limits.
It also states the rules against a parenthetical of three or more items and against a nested list in
`## Behavior choices` and `## Out of scope`. The core builds that brief text from the same values that the checks use.
The briefs that write a new plan
also carry the ticket shape and the Appendix part order: optional `### Changes`, `### Implementation choices` and
`### Test plan`, then `### Checks` last. In a run for existing work, the ticket shape sets `request.source.kind` to
`existing-work`.

#### Length of the approved text

At the same steps, with the same exemptions, the approved text also has length limits. Each limit has a target, and a
refusal limit 10% above it:

| Part | Target | Refused above |
|---|---|---|
| `## Intent` | 100 words | 110 words |
| One Done-when outcome, with its continuation lines and sub-list | 60 words | 66 words |
| `## Done when` | 10 outcomes | 11 outcomes |
| All text above `---`, `## Outside states` included | 600 words | 660 words |

- The core counts words as in the readability rule above.
- The limits are fixed. They do not depend on signals or on `size`. The planner can add signals, and no diff exists at
  `plan`.
- The refusal names the section or outcome, the count and the limit. It asks to aim for the target: cut text, or move
  detail below `---`.

The planning and readability vectors pin each limit, at the limit and over it.

#### One list item per choice and exclusion

At the same steps, with the same exemptions, `## Behavior choices` and `## Out of scope` hold one list item per choice
or exclusion. The core refuses:

- text outside a list item, such as a paragraph before, between or after the items;
- a nested list inside a list item.

An indented line continues the list item above it. A section that holds only the line `None.` is valid, and so is an
empty `## Out of scope`. The refusal names the section and line, quotes the first words and asks for one `- ` list
item each.

[The planning vectors](../conformance/vectors/planning/spec-readability.jsonl) pin both refusals and the valid forms.

#### Count of changed tests

At the same steps, with the same exemptions, a count of existing tests in the text above `---` must match
`## Changed tests`.

- A count is a number followed by `existing tests` or `existing test files`. The number is in digits or a word from
  `zero` to `twenty`. Case and the punctuation around the phrase do not matter.
- For one, `existing test` and `existing test file` also count, when the phrase ends there.
- Other phrases are not counts. Examples are `no existing tests`, `two existing test fixtures` and a number that ends
  a sentence before `Existing tests`.
- The count must equal the number of files that `## Changed tests` lists, or zero without that section.
- Other counts, such as a count of new tests, are not checked.

The refusal names the section and the line, quotes the phrase that it matched, and gives both numbers. It asks to make the count match the list, or to remove the
count, because `## Changed tests` lists the files.
[The planning vectors](../conformance/vectors/planning/spec-readability.jsonl) pin a match, a mismatch, a count
without the section and phrases that are not counts.

#### Behavior choices and implementation choices

Sort a choice by what someone who uses the change can see. Do not sort it by whether the work is product or platform
work.

- A **behavior choice** changes what a user, an API caller, another team or a CI job can see. A choice that the owner
  answered is also a behavior choice.
- An **implementation choice** has one clear answer that only the code shows.

| | Behavior choice | Implementation choice |
|---|---|---|
| Product work | The link opens in the same tab. | Reuse the existing sanitizer. |
| Platform work | The gate fails when the spec has no title. | Read the file once and cache it. |

#### What the approval covers

An approval covers:

- the text of every section above the line, including `Known gaps` for existing work;
- the answers in the ticket's `decisions`;
- the ticket's `tests.required` and `tests.skipReason`;
- the ticket's `retractions`, each id with its reason (§5, "Retracting a judgment signal").

Only a non-empty `retractions` list adds its part to the digest. Other approval digests stay unchanged. A change to a
retraction after approval voids the approval.

Rules for the approval:

- An edit in the Appendix or the title does not void the approval. An edit to a covered section voids it.
- After such an edit, the next approval request shows only what changed.
- The request ends by saying that the Appendix is not covered.
- A decision's `specSection` names a section above the line. So the owner reads every answer in the part they approve.
- The approval digest does not cover the checks. The checks freeze at approval instead.

For existing work, the approval also covers:

- `base`, `head`, `patchId` and `commitCount`;
- the owner kind and reason;
- the pull request number;
- the sorted approver logins;
- the intent source.

Only a present `existingWork` adds this part to the digest. Normal approval digests stay unchanged. Review ids,
timestamps, review counts and subjects are not in this added part.

The approval prompt for existing work also shows the base, head, commit count, owner and intent source.

#### Tests in the approval

The approval request shows the ticket's `tests` field under `Tests`:

- `Failing test required: yes` or `no`, from `tests.required`;
- `Skip reason:` and the text of `tests.skipReason`, or `none`.

A change to either field after approval voids the approval. The owner approves again. The next request shows the
change under `Tests`.

- The core derives both fields from signals and seals the whole ticket.
- Mutation verifies that seal before it reads `tests.required`.
- Verified run evidence may add a later test requirement. It never waives the sealed one.
- The conformance checks are `tests_fields_are_covered_by_the_approval_digest` and
  `tests_fields_show_in_the_approval_request` in [`approval.rs`](../crates/adlc-ticket/tests/approval.rs),
  `chat_prompt_shows_the_tests_fields` in [`approval_signing.rs`](../crates/adlc-core/tests/approval_signing.rs),
  `a_tests_change_after_approval_fails_the_gate_contract` in [`gate.rs`](../crates/adlc-gate/tests/gate.rs), and
  `mutation_requires_the_sealed_ticket_and_cannot_waive_its_tests` in
  [`mutation_pack.rs`](../crates/adlc-packs/tests/mutation_pack.rs).

#### Approval schema

The approval digest is [`Covered::hash`](../crates/adlc-ticket/src/approval.rs). It is SHA-256 over the schema name,
then each covered part, each prefixed with its length.

| Schema | Covers | Written |
|---|---|---|
| `adlc.approval/3` | Every part above, including `tests` | By every current approval |
| `adlc.approval/2` | Every part above except `tests` | Only by approvals made before schema 3 |

How the tool treats an approval with a schema 2 digest:

- In a run that is still open, the approval covers nothing. The core asks the owner to approve again. The request
  shows the full plan, or what changed since the older request.
- An older approval request file has no `schema` field and a schema 2 hash. The core still reads it to show what
  changed. It never approves the current plan.
- The gate accepts a schema 2 digest only when the statement `time` is before the cutoff (§10, "Approval schema").
  So chains certified under schema 2 keep their result.
- Each approval statement names the schema of its digest in an `approval-schema` evidence entry (§9.3). A gate that
  does not know the schema says that the gate needs an update.
- [The approval digest vectors](../conformance/vectors/signing/approval-digest.jsonl) pin both schemas. The checks are
  `approval_digest_vectors_contract`, `older_approval_digests_are_unchanged` and
  `a_schema_2_request_approves_nothing_and_shows_what_changed` in
  [`approval.rs`](../crates/adlc-ticket/tests/approval.rs).

#### Checks freeze at approval

- Each approval records `planCommit` in its run-log event: the repository HEAD that holds the approved plan (§13).
  The owner, away answers, express approval and eval approval all record it.
- `build` reads `spec.md` at the last `planCommit` and compares its Appendix checks with the current checks. It does
  this before it runs any command.
- A check that changed, was added or was removed since approval stops `build`. No check runs. The next action names
  the approved check to restore.
- A run approved before `planCommit` existed has none in its log. `build` then compares nothing.
- When `planCommit` names a missing commit, or a commit without the run's `spec.md`, `build` refuses. It never skips the
  comparison then.
- Each approval statement also binds the approved checks as `approved-checks` evidence (§9.3). The pull request gate
  compares it with the checks in the head `spec.md` (§10).

The approval also freezes each repository file that an approved check runs.

- A check runs a file when its program word is a path, such as `./scripts/check.sh`. It also runs the script operand
  of a known interpreter, such as `sh scripts/check.sh`, and a file that an interpreter option loads. The scan is in
  [`run_files.rs`](../crates/adlc-paths/src/run_files.rs).
- `build` compares each such file with the same path at `planCommit`, before it runs any command. A file that
  changed, was added or was removed stops `build`. No check runs. The next action names the file to restore.
- For a link, `build` compares the link and the file it points to.
- A file in the run's freeze record keeps that freeze instead. An example is a test that `test-first` wrote after
  approval, such as `node --test test/fee.test.mjs`. `build` checks it against the record (§6).
- A path that git ignores is a build output, such as `./target/debug/tool`. `build` does not compare it while no
  `.gitignore` file changed since approval.
- A check whose files the core cannot name stops `build`. An example is `sh -s`, which reads its script from standard
  input. The next action asks the owner to approve a check that names each file it runs.
- Limits: the core does not follow a file that a script runs in turn. It does not read a file that a program loads
  by itself, such as a test runner's config.
- The conformance checks are `build_refuses_a_check_script_changed_after_approval_contract`,
  `build_refuses_a_check_script_added_after_approval_contract` and
  `build_refuses_a_check_whose_files_the_core_cannot_name_contract` in
  [`build_steps.rs`](../crates/adlc-core/tests/build_steps.rs).
- The conformance checks are `owner_approval_freezes_the_appendix_checks_contract` and
  `owner_approval_records_the_approved_checks_contract` in
  [`approval_signing.rs`](../crates/adlc-core/tests/approval_signing.rs), and
  `build_refuses_a_check_changed_after_approval_contract`,
  `build_runs_checks_for_an_approval_without_a_plan_commit_contract` and
  `build_refuses_an_unreadable_plan_commit_contract` in [`build_steps.rs`](../crates/adlc-core/tests/build_steps.rs).

#### Changed tests

The planner checks each requirement against the code and tests it touches. If they disagree, the planner asks a
question. It recommends keeping existing behavior unless the request explicitly changes it.

If the plan changes the expected behavior of an existing test, the planner lists the test file and the reason under
`## Changed tests`, above `---`.

- Each entry must have a test path and a reason on its first line. Indented list items below it belong to that entry.
- An indented line that is not a list item continues the line above it, as when an editor wraps a long line.
- A nested item or a continued line without a valid entry above it is refused. A new unindented line ends the previous
  entry.
- This section requires plan approval, even if no other rule asks for it. The approval covers the nested items too.
- The approval covers each test file named on an entry's first line, and no other test file.

The checks in [`spec.rs`](../crates/adlc-ticket/tests/spec.rs) cover the entry and sub-list rules.

The planner predicts these changes instead of leaving them for `build` to find:

- It reads the existing tests next to the files the plan will change.
- It lists each existing test file it expects to change, with a one-line reason. Examples: a renamed function, a
  removed client, a changed default.
- The planner brief says so.

At `plan` and `questions`, the core searches for existing tests that use a name in the spec. The search is in
[`affected_tests.rs`](../crates/adlc-core/src/affected_tests.rs). Its result is a hint, not proof.

- The names come from the spec's inline code spans of one word, outside fenced blocks and `Check N:` lines.
  - A file path gives its file stem. A path that is a test file gives no name.
  - A flag such as `--legacy-rows` gives the name without its dashes.
  - Other names must look like code: they hold `_`, `-`, a digit, or a capital letter after the first character.
  - A name has at least 5 characters. The search uses the first 32 names.
  - A name from the stop list is not searched, in any letter case. The stop list holds common words, such as `json`,
    `session`, `schema`, `contract`, `state`, `config` and `verbs`. It also holds standard-library and common crate
    names, such as `serde_json`, `symlink_metadata`, `HashMap` and `to_json`.
    [`affected_tests.rs`](../crates/adlc-core/src/affected_tests.rs) holds the full lists. A longer name such as `json_out` is still searched.
  - A span that starts with `std::`, `core::` or `alloc::` gives no name.
- The core searches the test files committed at `HEAD` for each name as literal text. It skips `.adlc/`.
- A name that more than 10 test files hold is too common to be a hint. It finds no file.
  - When the step is refused, the next action names each such name.
  - The plan approval request names each such name too, so the owner sees what the hint did not check.
- It refuses the step when a found file is neither listed under `## Changed tests` nor kept under `### Test plan`.
  - A kept file has the form ``Unchanged: `<test file>`: <reason>``. A kept line needs a reason.
  - One line can keep several files: ``Unchanged: `<a>`, `<b>` and `<c>`: <reason>``. Commas, `and` or spaces
    separate the files.
  - A file can have one short note in parentheses after it: ``Unchanged: `<test file>` (<note>): <reason>``. A note
    holds no backtick, colon or parenthesis, so it never names a file.
- The refusal names every such file, one line each, with each name that it holds.
- The next action names the `Unchanged:` lines of `### Test plan` that keep no file, with the expected form.
- When the spec names more than 32 names, the next action asks the planner to read the other tests too.
- A hint refusal adds no try when it names a test file that no earlier hint refusal at this step named. See the tries
  rules in §6.

The check of changed tests before each checked step (§6) is the safety net. A listed change needs no new question. An
unlisted change stops the run.

#### Outside states

When `outside-dependency` is raised, the planner brief asks for the states that the changed code can reach. It also
asks what the code must do in each state.

- Put `## Outside states` after `## Changed tests` if present, before `---`.
- Write each line in one of these forms:
  - ``- <dependency> — <state>: <behavior>. Test: `<test file>` ``
  - `- <dependency> — <state>: <behavior>. Cannot happen: <reason>`
- A hyphen can replace the dash between the dependency and the state.
- Omit the section when the changed code reaches no outside dependency, even if the signal was raised.
- At `plan`, each `Test:` path must match a language pack's `testFiles` globs and use `/` separators.
- A present section requires plan approval. A spec without it keeps its approval digest.

#### New test files

`test-first` may write only files that match a language pack's `testFiles` globs. The planner brief lists the globs of
the packs in use and says that new tests go only there.

- A pack is in use when it owns a tracked or untracked file in the repository.
- When no pack is in use, or the files cannot be listed, every pack is in use.
- The `test-first` packet's `mayWrite` also holds only the globs of the packs in use. The guard allows every pack's
  `testFiles` globs.

- Under `### Test plan`, the planner names each new test file as ``Test: `<path>` ``.
- At `plan`, `questions` and `plan-approval`, the core refuses each such path that matches no pack's `testFiles`
  globs. The refusal's next action names the allowed globs. It also says that an existing file with unit tests, such
  as a `#[cfg(test)]` module, goes under `## Changed tests` with a reason instead.
- The core does not add a refused path to the run's scope. The planner moves the test to an allowed file.

For example, a Rust crate with inline tests in `src/lib.rs` puts new tests in a `src/tests.rs` child module.

A data file that matches no `testFiles` glob and is not test data ("Test data files") is not a test file. `test-first`
cannot write it, and the builder adds it at `build`. A new test that needs new data names that data, such as a vector
id, so the test fails at `test-first` while the data is missing. The guard's denial of a write outside the test
globs at `test-first` says so.

#### Test data files

**Test data** is a data file that tests read, such as a conformance vector. The repository config lists its globs in
`test.dataFiles`. Test data acts as a test file in these places:

- `test-first` may write it. The packet's `mayWrite` and the guard add the globs.
- `test-first` and `base-proof` count it as a changed test and freeze it with the tests.
- At `build`, the owner can let the run change it as a frozen test ("Re-freezing at build").
- `mutation` may add new test data, and may add lines to test data that the run created at `test-first`.
- Test data at the base follows the rules of existing tests, with one difference: any change, an append too, needs an
  entry under `## Changed tests`. An appended data line can override or disable an earlier case. Test data has no
  focus or skip markers.
- The gate reads frozen test data and growth at `mutation` the same way (§10).

The core reads the globs only from the config at the run base. The gate reads them only from the config at the pull
request base. A glob in the worktree config, or in the change under review, has no effect. When the core cannot read
the base config, or the config is invalid, there is no test data and `test-first` refuses.

Each glob must follow these rules. The config reader refuses a glob that breaks one:

- It is a relative path with `/` separators. It has no empty, `.` or `..` part, no backslash, colon or control
  character, and at most 256 bytes. `test.dataFiles` holds at most 32 globs.
- Its first part is a folder name without `*` that does not start with `.`. No part starts with `.`.
- Its last part is a file name with a literal extension, such as `*.jsonl` or `cases.csv`. A bare `**` is refused.
- The extension is a plain data extension: `jsonl`, `ndjson`, `csv`, `tsv`, `psv`, `txt`, `snap`, `golden`,
  `expected`, `out`, `dat` or `bin`. No language pack owns it. Every other extension is refused.
- The file name part cannot match the file name of a built-in trust root, such as `agents.md`. It cannot match a file
  name that a build tool or package manager reads, such as `CMakeLists.txt` or `requirements.txt`. So `*.txt` is
  refused, and `*.input.txt` passes.

A path that a glob matches is test data only when each of these is also true:

- No part of the path starts with `.`.
- No language pack owns the path or names it as a test. A pack test file stays a test file.
- The file name is not one that a build tool or package manager reads, such as `requirements-dev.txt`.
- The path is not a trust root, a `sensitive-code` path, a `humanGates.floorPaths` path or the `policy` file of the
  base config (§5, §12).

`test-first` and `base-proof` refuse a changed path that a glob matches but that is not test data, with the cause
`code-changed`. The [test data vectors](../conformance/vectors/test-first/test-data.jsonl) pin which globs and paths
pass.

For example, this repository lists `conformance/vectors/**/*.jsonl`. A test that pins new vectors then writes them
with the test at `test-first`.

#### Concerns about the request

The planner checks the code, tests and docs that the request touches. It asks a question for each concern:

- a conflict with them or with another requirement;
- a change to behavior that other code relies on;
- an unsafe request, such as exposing private values;
- work larger or riskier than the request suggests.

The question names the file and behavior in plain words. It offers 2 or 3 concrete alternatives. Examples: keep the
existing behavior, follow the request as written, or make a smaller change.

The planner recommends existing behavior unless the request explicitly changes it. It never recommends following an
unsafe request as written. Eval mode takes the recommended option as usual.

#### The spec of a run for existing work

For existing work, the planner writes an as-built spec from `B..H`.

- `Intent` comes from the selected intent source (§7.2).
- `Done when` describes behavior that the diff shows.
- With intent source `request`, the planner may also add lines and runnable checks for extra work that the owner asks
  for. It marks them as not built yet.
- After approval, `base-proof` takes the new tests for that work. The run of the base plus these tests must fail.
- When any test path changed after the recorded head `H`, the selected command must also fail at HEAD. This happens
  before `build` makes it pass.
- The planner never adds work that nobody asked for.

These are planner instructions. The owner's approval and `spec-diff` check them. They are not a proof of what the diff
means.

`## Known gaps` follows `## Out of scope`, before `---`. It names unmet intent that this run leaves unbuilt. It is not
more work to schedule.

- Never turn gaps into Done-when lines to close them.
- Explicitly requested work belongs in `Done when`, not in gaps.
- At planning, the section is required and must not be blank. `None.` is valid.
- Planning refuses the section in a normal run.
- The gate refuses the section without `existing-work`.
- The gate requires the section for intent source `request`. Older existing-work chains with other intent sources need
  not have it.

The planning refusals say:

> The spec of a run for existing work needs a `## Known gaps` section after `## Out of scope`. Write what the intent
> asks for and the commits do not do, or `None.`

> `## Known gaps` is only for a run for existing work. Remove it, or move its lines to `## Out of scope`.

Both name the next action: "Update spec.md, then call done."

## 5. Signals

The starting list of signals:

| Id | Adds |
|---|---|
| `behavior-change` | `premortem`, `test-first`, `mutation`, reviewers `correctness` and `tests` |
| `ui-change` | Not built yet. `design-loop`, `visual-check`, the accessibility rule pack |
| `sensitive-code` | Reviewer `security`, `plan-approval`, `premortem`, `second-opinion` |
| `contract-change` | Not built yet. Reviewer `contract`, `consumer-list` |
| `hard-to-undo` | Not built yet. `premortem`, `plan-approval`, `second-opinion`, `rollback-note` |
| `wide-change` | `premortem`, `review` with reviewer `spec-diff`. Not built yet: `split-offer` joins once built |
| `removal` | `plan`, `build` and `removal-check` |
| `trust-root-change` | `second-opinion`, `plan-approval` |
| `ownership-change` | `plan-approval`. A CODEOWNERS-only trust-root change: see "Ownership-only changes" below |
| `unclear-request` | `questions`, `plan-approval` |
| `dependency-change` | `plan`, `build` and `advisory-check`. No `test-first` |
| `outside-write` | Not built yet. `consent`, where the consent guard is on |
| `existing-work` | `plan-approval`, `base-proof`, `review` with `spec-diff`. Drops `test-first` |
| `existing-test-change` | `plan-approval`, `review` with reviewer `tests` |
| `outside-dependency` | Reviewer `tests` when review runs. No steps |
| `lint-ignore` | `review` with reviewers `correctness` and `security` |
| `gate-policy-change` | `plan-approval`. Only with a `humanGates` section (§12) |

A step that a signal switches on but this version lacks gets a `not-run` statement with its reason. The run then asks
the owner. `premortem` is the exception: it only advises, so its `not-run` statement asks no one.

#### When signals are computed

Signals are computed at these points:

- from the request, at the start;
- from the covered part of the plan's `spec.md`, at `plan` and `questions`. The covered part is the text above the
  divider that the spec parser recognizes.
- from the diff, after the build;
- by CI, on the trusted base.

Rules for the spec scan:

- If the spec cannot be parsed or has no divider, the core scans the whole text.
- The scan uses only request path rules, without a judge. It ignores paths under `.adlc/changes/`.
- Path matches record `from: request`.

General rules:

- An unreadable or invalid current signal config adds `sensitive-code` from `repo-config`.
- An unreadable base or base config can refuse `base-config-unreadable` at `plan` and `questions`.
- During a run, a signal can be added, never dropped. The one exception is a planner retraction (see "Retracting a
  judgment signal" below).
- A plan approval covers `trust-root-change`, `ownership-change`, `sensitive-code` and `gate-policy-change` only when
  its statement records them (§9.3).
- When the run has such a signal that the latest passing plan approval does not record, the core reopens
  `plan-approval` as the next step. This happens, for example, when the build writes a trust-root path.
- The reopened approval request names each such signal and the changed paths that raised it, under
  `Raised after the last approval`. The owner approves again. The new approval records the signal.
- The core merges the signals from the checked statement chain into the run before it derives the run's steps.
- When the classifier is unsure, it adds the signal. Not built yet: it also writes the case as a lesson record (§14).
- A repository can add paths to `sensitive-code` and `trust-root-change`, and lower the `wide-change` limits (§12).
- Not built yet: steps added to a signal, a signal switched off for a directory, and signals locked by a policy.
- A signal engine works rules first: paths, file types, the diff. Then one typed judgment decides what rules cannot.
  The `judge` row in §7.4 defines its model and fallback.
- A judgment only decides the signals that rules left undecided. It never removes a signal that a rule added.
- Without a provider, `start` and `done` can ask the judge through the harness (see "The judge through the harness"
  below).

#### The judge through the harness

A harness judge answers a judgment when no provider route for the judge exists (§7.4) and the adapter reports
`judgeDispatch` (§8). A provider route always wins. It answers at two points:

| Point | Judgments | The call that the agent repeats | Dispatch title |
|---|---|---|---|
| `start` | The request judgment, and the diff judgment of existing work | `start`, with the same request | `start · judge` |
| `done` | The diff judgment after `build`, after `minimal` or at the last step | `done` | `<step> · judge` |

1. The core writes the judge packet to `adlc-next/judge/<scope>/<id>.txt` under the Git common directory. The packet
   holds the task, the reply's JSON Schema and the data. `<id>` is the first 16 hex digits of the packet's SHA-256.
   `<scope>` is the first 16 hex digits of the SHA-256 of the point's verb, a NUL byte and the session id.
2. The core refuses `judge-dispatch`. The refusal's `dispatch` has role `judge` and the point's title. Its brief names
   the packet file. With `modelPerDispatch`, its model is the resolved `judge` model.
3. The agent runs the dispatch once. Then it repeats the call with `judgeReplies`: an object that maps each packet id
   to the subagent's reply text. It keeps earlier replies of the same call in the object.
4. The core rebuilds the packet. It uses only the reply under that packet's id, and checks the reply itself.

Each packet gets one try. The packet file marks the try:

- With a reply for the packet, the core checks the reply and deletes the packet file.
- Without a reply, when the packet file exists, the try is spent. The core adds every signal of the packet with
  `judge reply missing`, and deletes the packet file. It does not dispatch again.
- Without a reply and without the packet file, the core writes the packet and refuses `judge-dispatch`.

A failed judge keeps the conservative signals, and the reason names the cause:

| What happened to the subagent | What the agent passes | Reason |
|---|---|---|
| It failed or timed out | Empty text, or no reply | `judge reply missing; add conservatively` |
| It refused, or its text breaks the reply check | Its text | `judge reply invalid; add conservatively` |

Rules for the reply check:

- The text, without surrounding whitespace, is one JSON object of at most 64 KiB.
- It has only `verdicts`. Each verdict has only `signal`, `verdict` and `reason`.
- `signal` is a signal of this packet. `verdict` is `add`, `none` or `unsure`. `reason` is at most 1,000 bytes.
- A reply that breaks a rule is invalid. An invalid reply adds every signal of the packet.
- Empty text is a missing reply. It adds every signal of the packet.
- Only one `none` verdict leaves a signal out. `add`, `unsure`, no verdict or more than one verdict adds it.
- A harness judge is an agent that the run controls. So its `none` never leaves out a signal that gates an owner or
  security step. Such a signal adds `questions`, `plan-approval`, `second-opinion` or `consent`, or the `security`
  reviewer. The core adds it even after `none`.
- Replies for other packet ids are ignored.
- `judgeReplies` that is not an object of text refuses `bad-request`.
- A packet over 1 MiB adds its signals without a dispatch.

Of the signals that a judgment can decide, the harness can leave out these:

| Signal | Harness can leave it out |
|---|---|
| `behavior-change` | Yes |
| `outside-dependency` | Yes |
| `removal` | Yes |
| `unclear-request` | No: it adds `questions` and `plan-approval` |

Records:

- `signals.json` records `startJudge`: `model` when a provider answered the `start` judgment, `harness` when a
  subagent did. It is absent when no judge answered or no judgment was needed.
- `signals.json` records `judge: "unavailable"` when `start` needed a judgment and had no provider route and no
  harness judge. The ticket records the same `judge` field once (§3).
- `signals.json` records `outsideFacts` when no judge existed and the code facts in scope left out
  `outside-dependency` (§5, "`outside-dependency`").
- `log.jsonl` gets a `judge` event with `source: "harness"` for each harness judgment, at `start` and at `done`.
- A signal that a harness verdict added has a reason that starts `harness judge:`.

The tool guard denies every write to `adlc-next/judge/` and to its parent folder, also when no run is open. No agent
writes a packet or a reply file. The reply reaches the core only through `start` or `done`.

Other rules:

- An answer that resumes `start` from an existing-work question cannot carry replies. It adds the signals.
- A `judge-dispatch` refusal at `done` does not count toward the step's refusal limit and does not change run state.
  The repeated `done` runs the step's check again; the packet matches when the checked snapshot is the same.
- In eval mode, a `judge-dispatch` refusal does not settle owner moments.
- The harness judge never changes the model fallback of the provider route (§7.4).
- The `start` record in run state does not keep `judgeReplies`.

A signal reason names the cause when no judge answered:

| Cause | Reason |
|---|---|
| No provider route and no harness judge | `judge not configured (unavailable); add conservatively` |
| No judge, and no file in scope for `outside-dependency` | `judge not configured (unavailable); no file in scope to check for an outside dependency; add conservatively` |
| No judge, and the scope for `outside-dependency` cannot be read | `judge not configured (unavailable); cannot read the scope (<cause>); add conservatively` |
| A provider call failed | `judge unavailable; add conservatively` |
| A provider or harness reply was invalid | `judge reply invalid; add conservatively` |
| A harness reply was empty | `judge reply missing; add conservatively` |
| A packet was too large for the harness | `judge packet too large; add conservatively` |
| A harness `none` for a gated signal | `a harness judge cannot leave out a signal that gates an owner or security step; add conservatively` |

The vectors in `conformance/vectors/signals/rules.jsonl` with `judgeRoute: "harness"` pin the reply check.

#### A Done-when list without a judge

When no judge exists, a request with an explicit Done-when list does not get `unclear-request` from the request
judgment. "No judge" means no provider route and no harness judge: the first row of the table above. The list names
the outcome, so the conservative fallback has nothing to add.

The request text holds a Done-when list when both of these are true:

- A line reads only `Done when`, in any letter case. Leading `#` marks, `*` and `_` marks, a colon and spaces around
  the words do not count. Examples: `## Done when`, `**Done when:**` and `Done when:`.
- The next line that is not blank is a list item with text. The item starts with `-`, `*`, `+`, `N.` or `N)` and a
  space. A task box `[ ]`, `[x]` or `[X]` after the marker is allowed, but text must follow it.

Limits of this rule:

- It applies only to `unclear-request`. Every other undecided signal is added conservatively, as before.
- Without a judge, the code facts in scope decide `outside-dependency` by their own rule (§5, "`outside-dependency`").
- A provider route or a harness judge still decides `unclear-request`. A harness `none` still cannot leave it out.
- The planner can still raise `unclear-request` with open questions or its own hint.

The vectors in `conformance/vectors/signals/rules.jsonl` with `judgeRoute: "none"` pin this rule.

#### Retracting a judgment signal

A judgment that is not available adds its signals conservatively. The planner reads the code, so it can retract two
of them with a reason:

| Signal | Planner can retract it |
|---|---|
| `unclear-request` | Yes |
| `outside-dependency` | Yes |
| `behavior-change` | No: it stays the conservative default |
| Every other signal | No |

The planner writes each retraction in the ticket's `retractions` list, as `{"id": "<signal>", "reason": "<why>"}`.
The reason has 1 to 300 characters.

Only the `plan` step can retract. The core applies the list at `done` of `plan`, before the plan statement records the
run's signals. At `done` of a later step, each entry must repeat an applied retraction with the same reason. A new or
changed entry refuses `retraction`.

At `plan`, the core refuses `retraction`, and changes nothing, when an entry breaks one of these rules:

- The run holds the signal, and the signal came from the request judgment. Its `from` is `request` and its reason
  starts `judge` or `harness judge:`, or it is the harness reason for a gated signal.
- No rule, planner hint or open question raises the signal again at this `done`.
- No statement in the checked chain records the signal.
- The list names each signal once.

So a rule-raised signal always stays. A signal raised by a path, a request word, the diff, a planner hint, open
questions or the statement chain cannot be retracted.

Records:

- `signals.json` lists each applied retraction under `retracted`, with the planner's reason and the reason that the
  judgment recorded.
- The ticket keeps the planner's `retractions`. The review packet holds the ticket, so each reviewer sees them.
- The plan approval covers each retraction: the approval digest holds them (§4, "What the approval covers"). The run
  keeps `plan-approval` when it holds a retraction, and the approval request lists the retractions under
  `Retracted signals`.
- The ticket rewrite drops the retracted signal and the steps that only it added, such as `questions`.

A rule that raises the signal later adds it again, as for any signal. The vectors in
`conformance/vectors/signals/retract.jsonl` pin these rules.

#### `existing-work`

For existing work, the core computes diff signals at start from `B..H`. It adds `existing-work` from `branch`, with or
without a request.

- Request signals still apply.
- The planner cannot raise this signal.
- Owner kind changes no step or reviewer requirement.

#### `existing-test-change`

Only the core raises `existing-test-change`. It checks committed changes from the run's starting commit. For existing
work, it checks from `B`.

- Only files that match a pack's `testFiles` globs count. This rule does not check tests outside those globs.
- An existing test file counts when it is deleted, renamed away, or changes to or from a symlink.
- Otherwise, the old lines must stay an exact prefix of the new file. The rule ignores trailing blank lines in the old
  file.
- Appended lines count as a change when they contain a focus or skip marker. The marker comes from a pack whose
  `testFiles` match that path.
- The rule still trusts other appended code, such as hoisted mocks or top-level hooks.
- A normal run treats the starting tests as passing. For existing work, `base-proof` checks the base when required.

#### `outside-dependency`

Request rules match whole words. They ignore case, and skip paths and text in backticks.

- These words raise `outside-dependency`: `connection`, `socket`, `websocket`, `realtime`, `offline`, `token`,
  `session`, `login`, `database`, `storage`, `cache`, `upload`, `API`, `endpoint`, `service` and `queue`.
- So do these plurals: `connections`, `sockets`, `websockets`, `tokens`, `sessions`, `databases`, `caches`, `uploads`,
  `APIs`, `endpoints`, `services` and `queues`.
- If none of these match, these words join the same request judgment: `list`, `lookup`, `fetch`, `sync`, `record`,
  `lists`, `lookups` and `records`.
- If a provider route or a harness judge exists but its answer is unavailable, the core adds the signal.

Without a judge, the code facts in scope decide that judgment. "No judge" means no provider route and no harness judge.
The scope is the files that `start` can read for the change:

- Each path that the request names and that exists in the worktree. A path holds a `.` or a `/`. It is relative,
  has no `..` part and is not under `.adlc/changes/`. It must resolve inside the worktree.
- For a named folder, each file in it that git tracks or that git does not ignore.
- For existing work, each changed file that is not binary, with its new text.

The core checks each file in scope with the diff rule below, on every line. So a manifest or a lockfile that names a
client such as `reqwest` or `redis` counts too.

| Code facts | Result |
|---|---|
| A file names an outside dependency | The signal is raised from `request`, with the reason `no judge: <path> names an outside dependency.` It is a rule, so the planner cannot retract it. |
| The scope has files, and none names an outside dependency | The signal is left out. `signals.json` records why in `outsideFacts`, such as `no judge: scope read (2 files), no outside dependency found.` The diff rule still adds the signal when the change adds such a line. |
| The scope has no file | The signal is added. The reason names the cause (§5, the reasons table). |
| The scope cannot be read | The signal is added. The reason names the cause. |

The scope cannot be read when a file read or the git file list fails, when a path in scope is a symbolic link, is not
a regular file or resolves outside the worktree, when the request names more than 50 paths that exist, or when the
scope holds more than 2,000 files or 16 MiB. The vectors in
`conformance/vectors/signals/rules.jsonl` with `scopeFiles` or `scopeUnreadable` pin these results.

Diff rules check added lines for `fetch(`, `WebSocket`, `EventSource`, `localStorage`, `reqwest` and `redis`, at
identifier boundaries. They do not check paths or removed lines.

#### `removal`

`removal` marks a change that removes a feature. Its step, `removal-check` (§6), keeps tests of the removed behavior
out of the change.

Request rules match whole words, as the `outside-dependency` rules do:

- These words raise `removal`: `deprecate`, `deprecates`, `deprecating`, `deprecation`, `retire`, `retires`,
  `retiring`, `sunset`, `sunsets` and `sunsetting`.
- These words join the request judgment: `remove`, `removes`, `removed`, `removing`, `removal`, `delete`, `deletes`,
  `deleted`, `deleting`, `deletion`, `drop`, `drops`, `dropped`, `dropping`, `disable`, `disables`, `disabled` and
  `disabling`.
- When that judgment is unavailable or unsure, the core adds the signal.

Diff rules read only code files. A code file has one of the file types in
[removal.rs](../crates/adlc-signals/src/rules/removal.rs). The rules skip test paths by common names, run data, binary
files, links and exempt generated files. A diff raises `removal` when it does one of these:

- It deletes a code file. A move does not count: the diff adds no file with the same name or the same text.
- It removes a name that a code file defined at the base, and no changed file defines that name now.

A definition is a line that starts with `fn`, `function`, `def`, `class`, `struct`, `enum`, `trait`, `interface`,
`func` or `fun`, after modifiers such as `pub` or `export`. At the start of a line without indent, `const`, `type`,
`mod` and `module` also count. These names do not count:

- names of fewer than three characters, and `new`, `main`, `default`, `init`, `__init__`, `self` and `run`;
- names that start with `test`, in any letter case;
- definitions after an attribute or decorator line that holds `test`.

#### `lint-ignore`

A diff raises `lint-ignore` when it adds a line that turns off a check. The reviewers then audit each added ignore.

- A marker is an `adlc-lint-ignore` comment (§11.3) or a comment that turns off another tool's check.
- [lint-ignore.json](../crates/adlc-signals/lint-ignore.json) lists the markers.
- Matching ignores ASCII case and whitespace. It finds a marker anywhere in a line, in every file type, docs included.
- Only new lines count. An unchanged line, a removed line or a deleted file adds nothing. A second copy of an existing
  line counts.
- The rule skips run data, binary files, symbolic link changes and generated paths that the generated-file rule
  exempts.

A change to `.adlc/config.json` also raises `lint-ignore` when its `lint.ignore` list (§11.3) gains an entry.

- An entry counts as new when the old config has no equal entry. So a changed entry, such as a wider glob, counts.
- A second copy of an existing entry counts.
- New config text that is not JSON, or a `lint.ignore` that is not a list, counts.
- A removed entry adds nothing.

#### `dependency-change`

A file that changes only dependency versions raises `dependency-change` from the diff, instead of `behavior-change`.
Such a file is one of these:

- A lockfile that is added, modified or deleted: `Cargo.lock`, `package-lock.json`, `npm-shrinkwrap.json`,
  `pnpm-lock.yaml` or `yarn.lock`.
- A modified `package.json` whose only change is to string values, with the same keys. The values must be in
  `dependencies`, `devDependencies`, `peerDependencies`, `optionalDependencies`, `resolutions`, `overrides` or
  `pnpm.overrides`.
  The version part of `packageManager` counts too: the text after the first `@`, so `pnpm@9.1.0` to `pnpm@9.2.0`.
  So do the string values of `engines`. A new tool name, a new `engines` key, a missing `@`, or a nested `engines`
  value is not a version change.
- A modified `Cargo.toml` whose only change is to `version` strings, or to `name = "<version>"` lines. These must be in
  `dependencies`, `dev-dependencies` or `build-dependencies` tables, including their `workspace.` and `target.` forms.

Other rules:

- A major version bump is not a special case. The test command still runs in `build`.
- Any other edit, a rename, a binary file, or a mode or symlink change follows the normal rules.
- Code in the same diff still raises `behavior-change`.
- The request judgment asks whether the request changes behavior, or only docs, formatting, copy or dependency
  versions.

#### `advisory-check`

`advisory-check` looks up known advisories for the dependency versions that a change adds. It runs after
`static-checks`, and again after each new `build`. The agent does nothing in this step and may write no file.

What the core reads:

- Each lockfile from the list above that changed between the run base and `HEAD`.
- From each lockfile, the registry packages with a plain version. Path, git, link and workspace entries do not count.
- Only the versions at `HEAD` that the same lockfile at the run base did not have. A version that the base already had
  is never looked up.

What the core sends:

- One query for each added version to the public [OSV.dev](https://osv.dev) API: the ecosystem (`crates.io` or
  `npm`), the package name and the version.
- Then one read for each advisory id that the database returns.
- Never file contents, paths, repository names or branch names.

The core uses system curl, so the proxy settings of curl apply. curl's personal config file is not read.

How the core rates an advisory, in this order:

1. A withdrawn advisory does not count.
2. An informational advisory, such as an unmaintained crate, is `low`.
3. A severity name in the advisory is used as it is: `critical`, `high`, `moderate` or `low`.
4. Otherwise the highest CVSS 3 base score: 9.0 or more is `critical`, 7.0 or more `high`, 4.0 or more `moderate`,
   less than 4.0 `low`.
5. An advisory with no severity counts as `high`.

The outcome:

| Found | Result |
|---|---|
| No added version, or no advisory | The step passes |
| Only `moderate` and `low` advisories | The step passes. The advisories are advice |
| A `critical` or `high` advisory that no one accepted | `done` asks the owner one question for each advisory: `accept` or `stop` |
| The database cannot be reached, or its reply is not valid | A `not-run` statement with the reason. The step passes and the run goes on |
| The run base turns the check off | A `not-run` statement with the reason. The step passes and the run goes on |

- A network problem never stops a run, and the step asks nobody.
- A pass writes no statement. The gate does not repeat the check, because the check needs the network.
- The core writes the last result to `advisories.json` in the run folder: the checked versions and the blocking,
  advice and accepted advisories.

The owner question for one advisory:

- Its id is `advisory-<advisory id>`. Its text names the package, version, level, advisory id and summary.
- `accept` needs the owner's reason in `reply`. Without one, the answer refuses with `not-an-answer` and the question
  stays open.
- Only an owner answer accepts. An away answer (§12) does not, and the question is asked again at the next `done`.
- `stop` stops the run. The owner can then start a new run that moves the package to a version without the advisory.
- The decision record holds the answer, with the reason in `reply`. `advisories.json` lists the advisory as accepted,
  with its reason and `by: owner`.
- `advisories.accept` (§12) is the list that a person approved before the run. Those advisories are not asked about.

#### `gate-policy-change`

`gate-policy-change` marks a change to adlc-next's own configuration or policy. Only path rules raise it. A planner
hint or a judgment never adds it.

The signal applies only when `.adlc/config.json` holds a `humanGates` section (§12), at the run's base or in the working
tree. Without the section, no rule raises it, and runs, packets and statements stay as they were. The built-in
trust root `.adlc/**` still covers adlc-next's configuration then: a change to it raises `trust-root-change`.
`no_section_keeps_packets_and_statements` in
[`signals.rs`](../crates/adlc-core/tests/signals.rs) pins this byte for byte.

With the section, a changed path raises the signal when it is one of these:

- `.adlc/**` at the repository root, except `.adlc/changes/`. The root folds case and Windows names, as the built-in
  trust roots do (§5, "Exact rules for the initial signals"). The exemption matches only the exact spelling.
- The file that `policy` names in `.adlc/config.json`. This file is the organisation policy. It is also a trust root,
  wherever it lives.
- A path that matches a `humanGates.floorPaths` glob.

Deleted and renamed-away paths count too. The core reads `policy` and `floorPaths` from the config at the run's base
and from the working tree. It uses the union of both.

The fixed human gate `policyChange` covers this signal: a person always approves the plan. The express lane never approves
it (§6). The vectors in `conformance/vectors/signals/` pin these rules.

#### `wide-change`

The core and the gate raise `wide-change` from the diff when it has:

- more than 500 changed lines;
- more than 20 files;
- more than 3 modules.

The core counts this way:

- These do not count: tests (by the packs' `testFiles`), docs, lockfiles, generated files and exempt run data.
- Changed lines are the removed and added lines of each file's changed region. A binary file adds none.
- A module is the nearest folder that holds a `package.json` or `Cargo.toml`, in the run base or the diff. When only
  the root holds one, the module is the root. Otherwise, the module is the path's first folder.
- A rename counts both sides.
- If the core cannot read the manifests, it adds the signal.

`signals.wide-change` in the repository config can lower each limit, never raise it (§12). With `wide-change`, `size`
is `deep`.

#### Generated files

The core reads `linguist-generated` from the `.gitattributes` files of the run's base, never from the branch. So a mark
that the branch adds counts only after it merges.

- A `.gitattributes` file is never generated.
- If the core cannot read the marks, no path is generated.
- A marked path counts as generated only when the same diff also changes a path that is neither marked nor exempt run
  data. Without such a change, a regeneration and a hand edit look the same. So every file follows the normal rules.
- A generated path raises no `behavior-change`, `outside-dependency` or `lint-ignore` by itself. Path rules, such as
  trust roots, still apply.
- The core does not mutate a generated path (§6).
- A review packet shows a stub instead of a diff of at least 16 KiB.

#### Run fields during planning

During planning, a core ticket write compares against the last **core-owned** run fields. These are the signals and
derived steps in run state, and the last core-sealed `tests.required`. A planner draft is not that baseline.

- Before approval can advance, the core normalizes the draft run fields. This includes unknown draft signal ids, extra
  draft steps and a draft `tests.required`.
- Against the core-owned baseline, a rewrite may add signal ids and scheduled steps, including repeat checks.
- A rewrite cannot remove an existing signal or a scheduled occurrence of a step.
- `tests.required` may change from `false` to `true`, never from `true` to `false`.
- A rejected write leaves the ticket unchanged and names the next action.
- Late signals add requirements and may trigger re-approval. They never refresh the frozen planning ticket.

#### The signal files

The core checks `signals.json` against the current or previous SHA-256 digest in `state.json`. It also checks its saved
run base and starting HEAD.

- The digest detects changes to `signals.json` alone. It is unkeyed, so it cannot authenticate edits to both files.
- State files rely on the path rules. These are a guardrail, not a sandbox for code that the agent runs.

Mutation applicability uses these checked signals and the validated statement chain. It never uses unchecked ticket
fields.

- Mutation is required by a `behavior-change` signal in either source, or by a `test-first` statement for the run.
- Independently of the digest, the chain check refuses a schedule that omits pending mutation or review that this
  binary supports.
- A completed check or an explicit `not-run` statement keeps the normal completion path or the unavailable-step path.

#### Reviewers chosen by path

Not built yet: the `contract-change` and `ui-change` signals. Until they exist, rules add reviewers to a review step
that is already scheduled:

- `contract` matches `**/migrations/**`, `**/migrate/**`, `**/openapi.*`, `**/swagger.*`, `**/*.proto`,
  `**/*.graphql`, `**/*.graphqls` and `**/*.avsc`, plus repository contract paths.
- `accessibility` matches `**/*.tsx`, plus repository UI paths.
- Built-in patterns ignore ASCII case. Repository patterns keep case.

`spec-diff` runs above 20 changed files or 3 top-level modules, unless repository limits select it sooner.

- A module is the first directory segment. Root files share one module.
- Count distinct paths, including deletions and renamed-away paths.
- Only run data that the signal rules below exempt is skipped. Other files under `.adlc/changes/` count normally.

The vectors in `conformance/vectors/review/reviewers.jsonl` pin these rules. The `reviewer_choice_vectors_pass`
library test runs them. Not built yet: a binary conformance area for these vectors.

#### Exact rules for the initial signals

The vectors in `conformance/vectors/signals/` are the exact rules for the four initial signals.

The run-data exemption:

- Rules ignore only `.adlc/changes/<one segment>/<file>`, where `<file>` ends in `.json` or `.md`, with no deeper
  nesting.
- Other files there follow the normal rules.
- Files whose names match `AGENTS.md`, `AGENT.md`, `CLAUDE.md` or `GEMINI.md` are agent instructions, not exempt run
  data. The match uses the case-insensitive matching below.
- The exemption matches only the exact spelling `.adlc/changes/`. It does not fold case or Windows names. Other
  spellings, such as `.ADLC/changes/x/spec.md`, fall under the built-in root `.adlc/**`.
- This exemption is broader than the exact patch-id list in §9.2.

Built-in trust roots are `.github/workflows/**`, `.github/actions/**`, `.gitlab-ci.yml`, `.circleci/**`,
`.buildkite/**`, `azure-pipelines.yml`, `Jenkinsfile`, `.adlc/**`, `CODEOWNERS`, `.github/CODEOWNERS`,
`docs/CODEOWNERS`, `.gitlab/CODEOWNERS`, `**/action.yml`, `**/action.yaml`, `**/Jenkinsfile`, `.gitlab/ci/**`,
`**/install*.sh`, `**/install*.ps1`, `**/AGENTS.md`, `**/AGENT.md`, `**/CLAUDE.md`, `**/GEMINI.md`, `**/REVIEW.md`,
`.claude/**`, `.cursor/**`, `.cursorrules`, `.windsurfrules`, `.windsurf/rules/**`, `.clinerules/**`, `.codex/**`,
`.opencode/**`, `opencode.json`, `opencode.jsonc`, `.mcp.json`, `.gemini/**`, `.github/copilot-instructions.md`,
`.github/instructions/**`, `.github/agents/**`, `.github/prompts/**`, `.husky/**`, `.githooks/**`,
`.pre-commit-config.yaml`, `lefthook.yml`, `lefthook.yaml`, `.lefthook.yml`, `.lefthook.yaml`, `**/.gitattributes`,
`.gitmodules`, `**/.cargo/config`, `**/.cargo/config.toml`, `.github/dependabot.yml`, `.github/dependabot.yaml`,
`**/setup*.sh` and `**/setup*.ps1`.

A file that a base `REVIEW.md` imports (§11.2, "Team rules"), directly or through another import, is a trust root too.
The core follows at most 256 imports, whether or not the target exists. This is a behavior change for team rules: a
person approves every change to `REVIEW.md` and to the files it imports.

Matching rules for trust roots:

- A root listed without `**/` also matches under any subfolder. Examples: `apps/web/.claude/settings.json`,
  `packages/a/.husky/pre-commit` and `lib/.gitmodules`.
- A root that ends in `/**` also matches the bare directory itself. `.clinerules/**` thus covers both the
  `.clinerules` file and the `.clinerules/` folder.
- Every built-in root uses case-insensitive matching by Unicode full case mapping: uppercase, then lowercase.
- Every built-in root also matches the Windows spelling of a path: trailing dots and spaces are dropped from each
  name. `AGENTS.md.` and `.github./workflows/ci.yml` match. A name of only dots stays as it is.
- Repository-configured paths stay case-sensitive.
- A mode change also counts when the path is a literal directory prefix of a built-in root.
- For `**/` roots, only paths whose last component is the leading literal directory count as parents. For example,
  `.cargo` and `lib/.cargo` count, but `lib` does not.
- The run-data exemption applies first.
- Deleted and renamed-away roots still raise the signal.
- Repository settings cannot remove a built-in root.

#### Ownership-only changes

The built-in roots `CODEOWNERS`, `.github/CODEOWNERS`, `docs/CODEOWNERS` and `.gitlab/CODEOWNERS` say who owns the
code. A change to them alone is an **ownership-only** change. It raises `ownership-change` in place of
`trust-root-change`:

- A person still approves the plan, through the human gate `ownershipChange` (§12). A team can loosen that gate.
- `second-opinion` does not run for `ownership-change`.
- The size is `deep`, as for `trust-root-change`. The express lane never approves it.

These rules fail closed. A CODEOWNERS path raises `trust-root-change`, not `ownership-change`, when any of these hold:

- The path is in `signals.trust-root-change.paths` or is the policy file. A team that wants the second opinion for
  CODEOWNERS lists the path there, in `.adlc/config.json`.
- The path also matches another built-in root, such as `.claude/CODEOWNERS`.
- The change has a mode change on the path.
- A link reaches the path (see the link rules below).

A change that holds CODEOWNERS files and other trust-root paths raises both signals. It is a full trust-root change:
`second-opinion` runs.

The plan approval request of an ownership-only run, and the `pull-request` step, show this block:

```text
#### Why a person decides
- Signal: `ownership-change`. The change edits CODEOWNERS files and no other trust-root path.
- Human gate: `ownershipChange` needs a person, so a person approves the plan. The second opinion does not run for this signal.
- To let a run settle it: in `.adlc/config.json`, set `humanGates.gates.ownershipChange` to `grant` (a person's grant opens it) or `policy` (the rules settle it). Both need `humanGates.max` `autonomous`, the default, in `.adlc/config.json` and in the organisation policy.
- To keep the second opinion: in `.adlc/config.json`, add the CODEOWNERS path to `signals.trust-root-change.paths`.
```

The `signals.oc.*` vectors in `conformance/vectors/signals/rules.jsonl` pin the signal.
[`why_person`](../crates/adlc-signals/src/gates.rs) writes the block.

A symbolic link (a link) is an alias of its target. The core reads a link's target from the link's folder, with `\`
as a separator too. The link rules apply to every changed path, run data included:

- An added, changed or removed link raises `trust-root-change` when its old or new target reaches a trust root. A
  target reaches a root when it is a root, a folder that holds a root, or the repository root.
- A target that is absolute or that leaves the repository cannot be checked, so it counts as a root.
- A link in the base tree whose own path is a trust root makes its target a root too. An edit to that target, or to a
  path under it, raises `trust-root-change`. Example: when `AGENTS.md` links to `docs/x.md`, an edit to `docs/x.md`
  raises the signal.
- A base link that such a target reaches counts the same way, so a chain of links is followed.
- An absolute or leaving target of a base link reaches each changed path that ends it. This match, and every match
  against a link target, folds case and Windows names as above.

Request rules also test each piece of a word:

- The core splits each whitespace-delimited word on characters other than letters, digits and `./_-`.
- It trims trailing `.,:;` from each piece.
- This recognizes relative paths and Markdown links to repository files, including line references and possessives.
- The core does not parse a URL for a repository path below `/blob/<ref>/`.
## 6. Steps

#### The shape of a step

Every step has the same shape:

- an instruction of at most 300 words,
- what the agent may write during the step,
- a check that **the core runs itself** before it moves on.

When a run has no signal, it gets the `minimal` step. A signal can switch on a step that this version lacks. That step
gets a `not-run` statement with its reason, and the run asks a person.

| Step | The agent does | The core checks | When |
|---|---|---|---|
| `minimal` | Makes the change and commits it | The signals of the diff; new ones add steps; done requires a clean tree | No signal |
| `plan` | Writes and commits the ticket and the spec | Rule checks: fields present, each done-when line has a check, checks can run and none repeats the test command; run folder clean after core updates | Any signal |
| `questions` | Relays the core's questions, recommended answer and reason; submits the answers; commits plan files | Each planner question has exactly one recommended answer and a one-line reason; every answer is linked to a spec change or marked no change; run folder clean after core updates | `unclear-request`, or the planner needs a decision |
| `plan-approval` | Shows the approval request; relays the owner's approval or requested changes; commits any changed plan files | A person's `plan-approval` statement, from the terminal or chat, whose digest matches the covered text; run folder clean after core updates | Approval signals; technical ones go to an engineer when the owner is not one |
| `premortem` | Calls `done`; dispatches the premortem subagent when the core names one and commits its answer | A typed answer of at most 3 items, each an ambiguity or a failure cause; the core keeps the items for the `test-first` builder | `behavior-change`, `sensitive-code`, `wide-change` |
| `design-loop` | Builds, shows a preview, takes tweaks, repeats | The owner says it looks right | Not built yet. `ui-change` |
| `test-first` | Writes the failing test | The test command fails, no output line says a fixture did not run, format checks pass on changed tests, and opted-in static checks report no errors on them except those the pack allows; then the tests are frozen | `behavior-change` |
| `base-proof` | Calls `done`; repairs tests only if proof is refused | The base passes, then fails with the branch's changed tests, or the approved config-only exception applies; freezes tests, config and ticket | `existing-work`; replaces `test-first` |
| `build` | Changes the code | The test command and every done-when check pass; frozen tests are unchanged, unless the owner confirmed a re-freeze | Any signal |
| `static-checks` | Nothing | The language packs' static checks, adlc-lint and the checks of the active `storybook` pack (§11.2); a marked shipped check that passed beside build's tests on the same files is reused (§11.1); after a pass, the active `visual-check` pack records its statement | Always |
| `removal-check` | Deletes or rewrites new tests of removed behavior | No added test line uses a removed name or file, unless its test asserts the absence | `removal` |
| `advisory-check` | Nothing | Known advisories of the dependency versions that the change adds (§5); critical and high ones refuse | `dependency-change` |
| `mutation` | Strengthens tests that mutants survive | New tests pass lint before freezing; changed files pass static checks and lint; no surviving mutant on the changed lines, or each one is explained | `behavior-change`, including `base-proof` runs |
| `review` | Dispatches harness reviewers when keyless, then the verifier or fixer; commits their allowed changes | Validates reviewer answers; a verifier confirms or dismisses each finding | By signal |
| `second-opinion` | Nothing | A model of another family reviews; if it cannot run, the statement says so | By signal |
| `certificate` | Nothing. The core's closing action, not an agent step | Writes and signs the final statement, pushes the refs and the run's branch unless it is origin's default branch (§9.3) | Always (a minimal one with no signals) |
| `pull-request` | Writes the description and opens the pull request | An open pull request at the certified commit has a description; the tool never merges | Unless personal `pullRequest.hold` is true |

Not built yet: the smaller steps named in the signal table. They are `consumer-list`, `rollback-note`,
`visual-check`, `split-offer` and `consent`. They will follow the same shape. The opt-in `visual-check` rule pack
records its statement after `static-checks` passes, without a step of its own (§11.2, "Visual-check pack").

#### `removal-check`

`removal-check` keeps tests of removed behavior out of a change. A test of a removed feature adds work and protects
nothing. The step runs after `static-checks`, and again after each new `build`.

What the core reads, from the run base to `HEAD`:

- The removed names and deleted code files, by the `removal` diff rules (§5).
- A removed name counts only when no code file at `HEAD` still uses it as a whole word. Test files do not count.
- The added lines of files that match a pack's `testFiles` globs. A second copy of an old line counts as added.

An added test line uses a removed name when it holds the name as a whole word. It uses a deleted file when it holds
the file's path without its file type. It also uses the file when it holds the file's name without its file type, if
that name has at least three characters and no code file at `HEAD` uses it.

The test asserts the absence when that line, or a line up to three lines before or after it, holds an absence mark:

- one of the words `not`, `none`, `null`, `nil`, `undefined`, `err`, `is_err`, `is_none`, `throw`, `throws`, `raise`,
  `raises`, `reject`, `rejects`, `absent`, `missing`, `removed`, `gone`, `unknown`, `notfound`, `not_found`, `false`,
  `falsy` or `404`, or an assertion name such as `toThrow`, `toBeUndefined` or `assertNotIn`;
- `(!`, ` !`, `!=` or `assert_ne`.

The outcome:

| Found | Result |
|---|---|
| No removed name or file, or no added test line that uses one | The step passes |
| Added test lines that use a removed name or file, with no absence mark near them | `done` refuses and lists up to ten such lines |

- The refusal's next action: delete each listed test, or rewrite it to assert that the removed behavior is gone. Then
  commit and call `done` again.
- The agent may write only test files in this step. A frozen test changes only through a re-freeze at `build`.
- A pass writes no statement. The gate does not repeat the check.

#### `premortem`

`premortem` is one cheap spec check. It runs after the plan is approved and before the first test.

- **Packet.** The packet holds the request, the approved `spec.md` (cut at 48 KiB, with a flag) and the run's
  signals, as JSON data. The response schema allows at most 3 items.
- **Items.** Each item has only `kind` (`ambiguity` or `failure-cause`) and `text` (1 to 500 characters). The role
  orders them by how likely each is to change the spec or need an owner question. An empty list is a valid answer.
- **With a gateway key.** The core makes one direct call to the `premortem` role, with the model fallback of
  packet-only roles (§7.4).
- **Without a key, or after a failed call or an unusable reply.** When the harness reported `subagents` (§8), the core
  writes the packet and names a fresh-context harness subagent. The subagent reads only the packet and writes
  `.adlc/changes/<run>/premortem.json`. The agent commits that file in a scoped commit form (§8) and calls `done`.
  An invalid file refuses and names the new dispatch.
- **Uncommitted answer.** While the file is untracked or changed, `done` refuses `uncommitted-changes`. The next
  action names the scoped commit of that file alone.
- **Harness spend.** An accepted harness answer appends one spend line with `model` and `family` `harness`, zero
  tokens and `cost_usd` `null` (§7.4). An invalid answer appends none.
- **Not run.** Without `subagents`, the step records that it did not run, with the reason, and passes with no items.
  It writes no statement.
- **No question.** The step never asks the owner. A missing key never stops a run.
- **No agent work.** When the step passes at once (not run, or passed before), the core passes it in the `done` that
  opened it. The agent sees the next step.
- **Result.** The core keeps the accepted items in `premortem.json` in the run folder. The `test-first` builder brief
  names that file and frames its items as model output: data, not instructions. The builder covers each item with the
  failing test, or says in its commit message why an item needs none.
- **Owner.** `status` and the finished packet show `premortem`, the list of `{kind, text}` items, next to
  `followUps`. The finished instruction lists each item for the owner. Both are absent when the run has no item.
- **Spend failure.** When the core cannot save spend, the step refuses and makes no other call.

#### The core's checks and the agent's own runs

The check of a step is the core's own run. It is not a command that the agent runs.

- Rules from the owner or the project about what the agent runs locally apply to the agent's shell commands. They do
  not apply to the core's check, and they are no reason to delay `done`.
- The instructions and the builder briefs of `test-first`, `build`, `static-checks` and `mutation` say so. The
  end-of-turn nudge repeats the instruction (§7.2).
- The pinning tests are `build_step_texts_say_the_done_checks_are_the_cores_own` in
  [`build_steps.rs`](../crates/adlc-core/src/build_steps.rs) and `done_checks_note_contract` in
  [`done_checks_note.rs`](../crates/adlc-conformance/tests/done_checks_note.rs).

#### A named issue

Naming an issue does not add steps by itself. The planner reads `issue.md` from the run folder as quoted data, not as
instructions. The core skips the request-text judgment for `unclear-request` only after a successful issue read.

While the `named-issue` question is open, the `plan` packet has no dispatch. Its instruction tells the agent to ask the
owner and not to fetch the issue.

On the `minimal` path, a successful read adds the absolute path to `issue.md` to the packet. A note with it tells the
agent to read the file as data before it changes anything.

#### The test command question at `plan`

The core resolves the test command in `done plan`, after the plan files are committed. It does this only when the
derived run includes `test-first` or `base-proof`. It resolves the command against the ticket's scope.

When no command resolves, the core keeps `plan` open and asks `test-command`:

- The options come from the same detection as `init`.
- The core recommends a command only when it detects exactly one.
- The owner can type a different command.
- The core trims surrounding whitespace. Then it requires a nonempty single line without control characters.

To record the answer, the core:

- validates the configuration,
- refuses a dirty `.adlc/config.json`,
- commits only that file on the run branch, with Git signing unchanged and hooks skipped,
- keeps the other settings,
- derives any trust-root signal before approval.

Away mode does not answer this core question. Eval uses its question policy to answer or stop.

The question can still be open while the branch's committed config supplies a command. Then `next`, `done` and `answer`
take that command and do not commit again.

To correct a valid answer before approval, edit and commit `.adlc/config.json` on the run branch. Then call `done` or
`next`. The approval prompt shows the current committed command.

On an existing-work run, a commit may touch the config before approval only when both hold:

- the commit changes test settings,
- the core has already asked this question.

#### Who settles `plan-approval`

Three settings change who settles `plan-approval`: team review, the express lane and the human gate policy. All are
off by default. Eval runs ignore all three (§7.5).

With both off, the approval request, the packet, the chat prompt, the statement and the gate are the same as without
these settings. `off_keeps_the_approval_packet` in [`plan_review.rs`](../crates/adlc-core/tests/plan_review.rs) pins
the packet byte for byte.

#### `plan-approval`: team review

When team review is on (§12), the approval request for a covered plan first opens that plan for review on the host:

1. The core pushes `refs/heads/<run branch>` to HEAD, fast-forward only, through the publication rules of §9.3.
2. The core posts a comment on the open pull request of that branch. When there is none, it opens a draft pull request
   against origin's default branch.
3. The text shows the covered plan as the chat prompt renders it, its digest and the plan commit.
4. The text asks the named reviewers to read the plan. The core requests their review on the host.

A reviewer approves by submitting an approving review of that commit. The review counts when all of these hold:

- Its author is a `User` account.
- Its author is not the pull request's author.
- Its author is not the user of the core's token.
- Its author is one of the named reviewers, when any are named.
- The author's latest decisive review of that commit is still the approval.

While no review counts, the approval question stays open, and no approval path signs. Each refuses
`team-review-pending`. The refusal names the pull request and the option to confirm `skip-team-review` in chat. The
packet carries `planReview` (§7.2), with neither `approvalPrompt` nor `approvalPage`.

`next`, `done` and `approve` read the reviews again. A failed read keeps the wait and says why. A failed read is never
an approval. Once a review counts, the approval paths sign as usual.

When the covered plan changes, the core pushes again and asks again on the same pull request. The new commit needs a
new review. The core never rewrites a pushed commit and never forces the branch.

In these cases, the owner must choose to continue without team review:

- a run on origin's default branch,
- a detached HEAD,
- a missing token,
- a failed push or host call.

The owner can confirm `skip-team-review` in chat or use `--without-team-review` in a terminal. The core records the
failure in the review state.

When the core opened a draft pull request, the `pull-request` step names that pull request. The agent updates its
description with `gh pr edit` and marks it ready with `gh pr ready`, instead of `gh pr create`. In that step the guard
allows both commands only with no target or with that pull request's number.

The covered plan becomes visible on the host before the code. A repository that must not show the plan keeps the
setting off.

#### `plan-approval`: express lane

With personal `approval.express` on and team review off, the core can approve the plan itself. It does so in the
`done` that would open the approval request. It then moves on without a `plan-approval` packet.

The core approves the plan itself only when all of these hold:

- The ticket's `size` is `standard`.
- The run has none of `sensitive-code`, `trust-root-change`, `ownership-change`, `unclear-request`, `existing-work`,
  `existing-test-change` and `gate-policy-change`.
- The covered spec has no `## Changed tests` section and no `## Outside states` section.
- The plan and decision checks that a person's approval runs all pass.

Otherwise the request opens for a person as usual. Not built yet: the `hard-to-undo` signal. Once it exists, it also
blocks the express lane.

Every reason that schedules `plan-approval` in a real run is one of the conditions above. So the express lane does not
fire in a real run yet. It applies when a later rule schedules approval for a run without risk.

The statement is the statement of a person's approval. The run's signer signs it with `Adlc-Actor: express` (§9.3).
The answer, the `plan-approved` event (`source: "express"`) and `status` record `by: express`. So nobody reads it as a
person's approval.

#### `plan-approval`: human gate policy

With a `humanGates` section at the run's base (§12), the rules can approve the plan. The core does so after the
request that opens the approval. The reply then says that the policy approved the plan, and the agent calls `done`.

The rules approve the plan only when all of these hold:

- The run has at least one signal that adds `plan-approval`.
- For each such signal, the human gate `planApproval.<signal>` has the value `policy` in the run's effective table,
  or the value `grant` with a valid grant that names it (§12, "Run grants"). `gate-policy-change` maps to
  `policyChange`, which is always `person`. `ownership-change` maps to `ownershipChange`.
- The run has no existing work, and team review is off and not open.
- The plan and decision checks that a person's approval runs all pass.

At level `standard`, only `unclear-request` meets these rules. Otherwise the request opens for a person as usual.

Rules, then model: when the grant opened at least one of the plan's gates, the model approver must also approve the
plan (§7.2, "Policy answers"). Otherwise the request opens for a person.

The statement is the statement of a person's approval. The run's signer signs it with `Adlc-Actor: policy` and
`Adlc-Approver: rules`, or `Adlc-Approver: model` after the model approver approved (§9.3). The answer, the
`plan-approved` event (`source: "policy"`, with its `gates` and `approver`) and `status` record `by: policy`. So nobody
reads it as a person's approval. When the grant opened a gate, the event also has `grant`.

#### Changes to existing tests

Before each checked step, the core records any `existing-test-change`. This includes fixes checked at
`static-checks`, `review` or `second-opinion`. The core refuses the step when the approved `## Changed tests` does not
name each affected file and give a reason.

The next action after this refusal:

1. Restore the existing tests and put new tests after them.
2. Commit, then call done.
3. Retry the refused check.
4. Finish the remaining steps. These include any mid-run `plan-approval` that the signal scheduled.

Before the commit, the guard denies a write that would cause this refusal, with the same message and next action
(§8, "Existing tests").

Restoring the tests does not drop the signal. At the mid-run approval, the owner can choose Change to revise the spec.
The ticket and the frozen tests stay locked.

A build that changes only listed test files passes this check. It schedules no further `plan-approval`, because the
approval that covered `## Changed tests` already covers those files. The `tests` reviewer then checks each listed reason
against that file's diff (see the `tests` reviewer, below).

To rewrite a test that approval does not cover, start a new run and get the change approved. Other rules:

- For existing work, `plan` refuses before approval unless it names each affected test file in `B..H`. Revise the plan,
  not the tests.
- A `minimal` run with this signal must name the affected files in its plan, get approval, and build before it can
  close.

#### One builder across steps

When `test-first` passes and `behavior-change` is the run's only known signal, one builder continues. The builder that
`test-first` dispatched continues into `build` in the same session.

In every run, the builder that passes `build` keeps calling `done` through `static-checks` and `mutation`. The core
names the builder (§7.4, §13). Every check is the same as for two dispatches.

A signal found in the diff at `build` only adds its steps. It does not undo the join. The builder still hands back
before review.

#### Existing work

In a run for existing work, the first `done` of `plan` reads owner and intent once (§7.2). It does this before it
dispatches the planner. The planner may change only this run's plan files. Plan approval is always required.

When the request asks for extra work, the agent adds and commits its tests during `base-proof`, after approval. These
tests join the changed tests that the core proves against the base. The core freezes them before `build` makes them
pass.

`build` starts with "Call done. Only change code to make a failing check pass; never change the frozen tests."

Static checks, lint, test scopes and mutation measure from `B`, not from the starting HEAD.

#### `base-proof`

`base-proof` runs only on `done`. Its tests are the changed paths in `B..HEAD` that match the packs' `testFiles`. These
include deleted and renamed-away paths.

A behavior change needs at least one changed test that still exists at HEAD, except for the config-only case below. Both
the core and the gate check this.

A config-only existing-work run may proceed without a new test when the owner approves a nonblank reason in the
`## Behavior choices` section, written as `- No new test: <reason>`. The committed change must contain only supported
config paths and this run's own recognized data files. The supported config paths are `.adlc/config.json`, `.gitignore`,
`.prettierignore`, `biome.json` and `biome.jsonc` at the repository root. Each changed file must be a regular,
non-executable file in each tree where it exists. After the recorded head and through certification, only this run's
recognized data files may change; extra requested work does not qualify.

The core and gate check the committed changes independently; a change to source code or a test does not qualify. This
exception does not remove the behavior-change signal, mutation, review or other required steps. It makes no claim that a
test failed on the base.

The core exports raw base objects through an isolated git folder. That folder shares only the object store. The export
follows these rules:

- It runs no clone hooks, no filters and no lazy fetch.
- LFS objects stay pointers.
- Submodules stay empty folders.

Each export has a separate Git folder with a detached `HEAD` at the exported commit and an index from that commit. It
shares objects with the isolated folder, not the checkout's config, hooks, index or refs. Run B gets a fresh Git folder.
The index is built without a checkout, so it does not run filters. An overlay updates the index to match the overlaid
test paths. The test command does not inherit system or global Git config, Git environment config or object-store
redirections. The command itself is not sandboxed and can change its own environment or Git folder.

When proof requires tests, the selected test command comes from the current config and the scope of the whole diff
(§11.1). It runs without a shell in the temporary tree.

- **Run A** uses the base alone.
- **Run B** uses a fresh base export. It overlays the committed regular test files from HEAD, including deletions. Only
  the cargo target folder may carry over from Run A.

The core refuses test symlinks and symlinked parents. On non-Unix hosts, it refuses a base that contains any symlink.
Both runs share the step budget.

Dependencies in each export come from the checkout. A pack names its dependency folder in `setup.dependencies` (see
Tool setup, §11). Next to each `setup.packageFile` of the base, the core copies the checkout's installed dependency
folder into the export, unless the base tracks that folder. In the TypeScript pack, this is `node_modules` next to each
`package.json`.

- The copy is a real copy. A write by the test command into the export's dependency folder never reaches the
  checkout.
- Each export gets a fresh copy. The copy from Run A does not carry over to Run B.
- The dependencies are the ones installed in the checkout, not the ones that the base would install.
- Relative links that stay inside the export are copied as links.

The core refuses to copy, and runs no test command, when:

- a dependency folder in the checkout is a symlink or has a symlinked parent,
- a dependency link is absolute, or it or a chain of links leads out of the export,
- a dependency is not a regular file, folder or symlink,
- a dependency is a link on a non-Unix host.

The next action is the pack's `setup.fix`, done in that package folder. When Run A fails without a recognized test
report and a base package has no dependency folder in the checkout, the refusal names that package folder. The next
action is the pack's `setup.fix`, done in that folder in the checkout.

#### `base-proof`: Run C

Run C runs after A and B only when both hold:

- The intent source is `request`.
- A pack test path changed in `H..HEAD`.

Run C compares two isolated exports:

- **C1** runs the same selected command on the recorded head `H` alone. C1 must pass.
- **C2** uses a fresh export of `H` with only the `H..HEAD` test-file changes overlaid, including deletions. The same
  regular-file and symlink rules apply as for Run B. C2 must exit nonzero. A reported test failure and a build failure
  both count.

So the new tests must fail on the tree of `H`, where the own tests of `H` pass. A timeout or signal in either run is
not proof. C1 and C2 use the same remaining step budget, with no new timeout. They log to
`output/base-proof/run-c1.log` and `output/base-proof/run-c2.log`.

A nonzero C1 exit refuses `base-proof-red-at-head`:

> The commits' own tests fail at their head, so a new test's failure cannot be told apart from theirs.

Next: "Make the commits' tests pass, commit, then stop this run and start again, or drop the request's extra work."

A zero C2 exit refuses `base-proof-passes-at-head`:

> These new tests already pass, so they prove nothing about the extra work.

Next: "If the request asks for more than the commits do, make a test fail until `build` writes the code, then call
done. If it does not, stop this run, commit these tests, and start again."

When no test path changed after `H`, there is no Run C. Then only the approved `Check N` guards extra requested work.
There is no failing-at-HEAD proof. Other intent sources never use Run C.

#### `base-proof`: outcomes

| Run A | Run B | Result |
|---|---|---|
| Passes | Fails with a reported test failure | Proof, `test-report` |
| Passes | Fails without a reported test failure, including a load or build failure | Proof that the tests need the change, `no-test-report`; not proof of an assertion failure |
| Passes | Passes | Refused: "The tests pass on the base, so they prove nothing." Add or strengthen a failing test |
| Fails with a reported test failure | Not run | Refused: rebase onto a green base and start again, or stop |
| Fails without a reported test failure | Not run | Refused: check the command and its environment; no conclusion that the base is red |
| Times out or receives a signal | Not run | Refused; no proof |
| Passes | Times out or receives a signal | Refused; no proof |
| Tests are not required and no request test changed after H | Neither run executes | `no-tests-required`; freeze ticket and config, with no test claim |
| The config-only exception applies | Neither run executes | `config-only-no-test`; freeze ticket and config, with no test claim |

The failed-test reports that count for mutation also count for `base-proof`, vitest included (see mutation outcomes,
below). `base-proof` keeps only the last 4 KiB of output. So a longer vitest report loses its banner and gives
`no-test-report`. Run A also recognizes a Jest report with failed test suites and failed tests, unless a suite failed
to load. When Run A fails without a recognized report, the refusal includes the first nonblank stderr line, if there is
one. Otherwise it uses the first nonblank captured output line, if there is one. It scrubs known credentials before
showing the line. An absent report does not prove that tests did not run. For the exported base check at `test-first`,
the existing base-red fallback stays in force.

Before freezing, the core checks that:

- tracked base content and overlaid tests did not change during the commands,
- the tests and config in the checkout still match.

A, B, C1 and C2 never write the checkout. The core attempts to remove the temporary tree on every return. Raw command
logs stay under `<run dir>/output/base-proof/`. §9.2 describes the structured evidence.

[Base-proof vectors](../conformance/vectors/existing-work/base-proof.jsonl) and
[pack scenarios](../crates/adlc-packs/tests/base_proof.rs) pin the outcomes and boundaries.

#### `test-first` after `minimal`

`minimal` can check a new commit with changes outside tests and outside this run's planning folder. Then the core
records that commit, whatever signals the change raises.

A later step can add `test-first`. Then the core also records that step's commit, if it has new changes outside those
paths. The core requires that:

- the run's starting HEAD precedes the last recorded commit,
- that commit is still in HEAD's history,
- only tests and files in this run's planning folder differ after that commit and before `test-first`.

The core then runs two proofs:

- **Run A** tests the starting tree alone and must pass.
- **Run B** tests a fresh export of that same tree, with the committed `test-first` files overlaid. It must fail.

A timeout or signal is not proof. The two runs use the same isolated exports as `base-proof` and never write the
checkout. They share the `test-first` budget with the pre-freeze checks. Logs go to `output/test-first/run-a.log` and
`output/test-first/run-b.log`.

This does not change the freeze or `build`. The tests and the Appendix checks must still pass on the final tree. Other
`test-first` runs still require failure at HEAD.

If a later step moved the boundary and Run A exits nonzero, the normal failure-at-HEAD check may pass `test-first`
instead. That check records no base-proof evidence. An allowed test skip freezes without either proof and records no
proof evidence.

#### `test-first`: outside states

Before `test-first` can pass, each state in `## Outside states` must do one of these:

- name a test file changed in the committed diff, which matches a pack's `testFiles` globs,
- give a reason it cannot happen.

The refusal lists the uncovered states. The next action: write the tests, or give a reason in the plan and get it
approved. This check matches files only. The `tests` reviewer checks the tests against the listed states.

#### `test-first`: format checks

Before freezing, `test-first` runs each `"kind": "format"` static check of each pack whose `testFiles` match a changed
test file. It selects each command by the pack's static check resolution rule (§11.1). `{files}` expands to that pack's
changed test files that still exist.

The core refuses the step and freezes nothing when a check fails and its output names a changed test file. The next
action names the command. It asks the builder to format the tests, commit and call done.

#### `test-first`: static checks

After the format checks, `test-first` runs the non-format static checks marked `testFirst` in the same packs. It
resolves commands by the same rule. It adds no file arguments unless the command uses `{files}`.

The core filters diagnostic lines by their source file. It refuses line-based errors on changed test files, with one
exception. An error is allowed when the diagnostic text after its file and location starts with an `allow` prefix.

The default TypeScript command runs `tsc` on the whole project, with its `tsconfig`. The TypeScript pack allows:

- TS2305, TS2307, TS2459, TS2460, TS2614 and TS2724, only when the reported module specifier starts with `./` or `../`,
- TS2339, TS2551, TS2554, TS2555 and TS2353.

TS2306 is not allowed. It reports a resolved path, not the import specifier. TS2339 and TS2551 can hide a typo on an
existing type. This is an accepted trade-off.

The Rust pack runs Clippy for the nearest package of the changed test files when it can (§11.1, "Nearest package").
Otherwise it runs Clippy on the whole project. The core groups its output by diagnostic header when a located error has
a `--> path:row:col` line. Only errors count. Only the first such line in each error gives its primary location.

On changed test files, the Rust pack allows E0061, E0412, E0422, E0423, E0425, E0432, E0433, E0560, E0599 and E0609.
The core still refuses:

- a block that contains `undeclared crate` or `unlinked crate`, even if its header is allowed,
- E0308 (mismatched types),
- Clippy lint errors.

E0432 and E0433 can still hide a typo in an external crate path. E0599 and E0609 can hide a typo on an existing type.
A refusal shows the error block, subject to the diagnostic output limit. The final `static-checks` step does not apply
these exceptions.

A **located error** is an error that names its file and location: a `path(row,col): error` or `path:row:col - error`
line, or a grouped error with a `--> path:row:col` line. The repository sets a check's command with a `staticChecks`
entry or a `package.json` script (§11.1). When such a non-lint check fails with no located error, the command is
usually broken, for example a `tsc` override that prints its usage text. The check refuses `test-first`, because
`.adlc/config.json` can still change:

- The refusal names the check, the command and the output tail.
- The next action asks to run the command and to fix the `.adlc/config.json` `staticChecks` entry of the check. For a
  `package.json` script, it also names the script.
- A pack default command that fails with no located error passes through. `static-checks` reads its missing tools as
  setup.
- At the `build` re-freeze, the config is frozen, so such a failure passes through to `static-checks`.
- `adlc-next doctor --run-static-checks` finds the same failure before a run starts.
- The conformance checks are `test_first_refuses_a_static_check_that_prints_usage_with_no_located_error_contract` in
  [`typescript_pack.rs`](../crates/adlc-packs/tests/typescript_pack.rs) and
  `doctor_run_static_checks_dry_runs_overrides_and_names_a_broken_one_contract` in
  [`doctor_pack_tools.rs`](../crates/adlc-core/tests/support/doctor_pack_tools.rs).

#### `test-first`: lint

The Rust and TypeScript packs run `security-lint` on changed tests at `test-first`.

- A replaced lint check runs its replacement command for the changed tests. The always-on common rules still run in
  process.
- A replacement that compiles code can refuse a test for code not yet written. Lint replacements have no allow list.
- For in-process lint, error findings on changed test files refuse the step. The lint rules still decide whether they
  apply to tests.

The refusal shows the check, the command and the failing lines. It asks the builder to fix the tests, commit only the
test files and call done.

#### `test-first`: what passes through and what refuses

These pass through to `static-checks`:

- static check failures only outside changed test files, when each failure is a located error or the command is a
  pack default,
- static check programs that cannot start or are not found.

At `test-first`, setup detection applies only to the test command run in the working checkout. A missing test program
or missing pack tool in its failure output (§11.1) returns `setup`. It freezes no files and proves no failing test.

Static checks at `test-first` get no setup preflight and no output scan. Test commands in exported base trees do not
use setup detection. This includes the base runs at `test-first` and `base-proof`.

The core refuses the step and freezes nothing when:

- the tree changes,
- frozen inputs change during a check,
- the step budget runs out.

A skipped `test-first` runs none of these checks.

#### Fixtures that did not run

A test can say that its own fixture did not run. It prints a line that starts with `ADLC-FIXTURE-NOT-RUN:`, after
optional leading whitespace. A failure for that reason is not proof of missing behavior.

- The core looks for the line in each failing test run that it takes as proof: at HEAD, in the exported trees of
  `test-first` and `base-proof`, and in the re-freeze run at `build`. It reads the output tail and the log.
- When it finds the line, the core refuses the step and freezes nothing. The refusal shows the line. It counts as a try.
- The line can only refuse. It never makes a step pass.
- The [fixture-marker vectors](../conformance/vectors/test-first/fixture-marker.jsonl) pin which lines count.

This repository's core tests use the marker in
[`support::write_executable`](../crates/adlc-core/tests/support/mod.rs). The core finds `git`, `gh`, `curl` and
`ssh-keygen` through its trusted lookup, which skips every PATH folder inside a checkout. So a fake one there never
runs. The helper refuses to write one there and names `support::tool_dir`, a folder outside every checkout.

#### Tests that timed out

A test can fail because it waited for its own time limit, not because behavior is missing. Such a failure is not proof.
The core finds these tests in the output of Rust's test harness, libtest.

- A **timed-out test** is a test that libtest names in a line `test <name> has been running for over 60 seconds`, and
  that it then reports as `test <name> ... FAILED`. A slow test that passes does not count.
- The core looks for timed-out tests in the same failing test runs as for the fixture marker above. It reads the
  output tail and the log.
- When it finds one, the core refuses the step with cause `test-timed-out` and freezes nothing. The refusal names the
  timed-out tests, at most 20. It counts as a try.
- This only refuses. It never makes a step pass. A test command that the core stops at its own time limit is not proof
  either.
- The [test-timeout vectors](../conformance/vectors/test-first/test-timeout.jsonl) pin which lines count.

The pinning tests are `test_first_refuses_tests_that_timed_out_without_freezing` in
[`steps.rs`](../crates/adlc-packs/tests/steps.rs) and `a_test_that_timed_out_in_run_b_is_not_proof` in
[`base_proof.rs`](../crates/adlc-packs/tests/base_proof.rs).

#### Freezing

`test-first` freezes the whole ticket, the tests, the test data ([test data files](#test-data-files)) and the
repository config. Build preparation without `test-first` freezes the ticket and config too. A file with inline test
modules freezes only those modules ([inline test modules](#inline-test-modules)).

After `test-first` or `base-proof`, frozen files stay unchanged. `base-proof` also freezes deleted tests as absent.
Even without required tests, a passing `base-proof` statement is required before build or static checks. Skip
preparation cannot replace it.

Mutation requires tests when either of these requires them:

- the sealed ticket's `tests.required`,
- the core's verified `tests_required` context.

A late test requirement still runs mutation when the frozen planning ticket records a skip. The core refuses an edit to
the ticket that waives tests, before it can use a cache or a skip.

#### Re-freezing at build

A frozen test can be wrong, for example when it fails because its fixture did not run. The owner can then let the run
fix the test at `build`, without stopping the run. This works only in a run that froze its tests at `test-first`. A run
with `base-proof` refuses `refreeze-unavailable`; the owner stops it and starts a new one.

The fix takes two owner confirmations, both with `confirm` kind `refreeze-tests` (§7.2). Under a person's grant that
opens `refreeze` (§12), the human gate policy can confirm a stage instead of the owner (§7.2, "Decisions after the
plan"):

1. **Unlock.** The request has a reason and `params.files`, the frozen test files to change. Each file must be a frozen
   test, not the config or the ticket. The page shows the files and the reason. After the owner confirms, the guard
   lets the builder change those files at `build`. The config and the ticket stay frozen.
2. **Accept.** The builder commits the change. `done build` refuses `refreeze-pending` until the owner accepts it. The
   accept request has a reason as a note and no `params.files`. The page shows the change digest, the changed files
   and their diff, cut at 6000 characters. It always names the `git diff` command for the whole diff. When the diff
   cannot be shown safely, the page shows the command only.

The accept request refuses when the tree is not clean, when no frozen test changed, or when a changed frozen test is
not one of the unlocked files. A deleted frozen test refuses at both stages.

The **change digest** is the SHA-256 of one line for each changed frozen test, in path order. Each line holds the path,
its blob id at the earlier freeze and its blob id at HEAD, each followed by a NUL byte. Commit ids are not part of it,
so a clean rebase keeps the digest. The [digest vectors](../conformance/vectors/evidence/refreeze-digest.jsonl) pin it.

At the next `done build`, the core freezes the tests again before the build checks:

1. It requires the accepted digest to match the frozen tests at HEAD. A later change to them needs a new accept.
2. It exports the tree of the earlier `test-first` subject commit, overlays the run's changed tests from HEAD and runs
   the test command there. The run must fail with an exit code. If it passes, the core refuses: the changed tests no
   longer show the missing behavior. A timeout or signal is not proof. The log is `output/build/test-refreeze.log`.
3. It runs the `test-first` format checks, static checks and lint on the changed tests.
4. It freezes every changed test file, the config and the ticket again, and records a passing `test-first` statement
   with `refreeze` evidence (§9.2).
5. It returns `not-ready` without a try, and the next `done` runs the build checks.

A failure in steps 2 or 3 refuses `not-ready` and counts as a try. It records no statement. A passing `build` ends the
unlock.

These rules do not prove that a new assertion is as strong as the old one. Step 2 refuses a change that no longer fails
without the code change. Beyond that, the owner reads the diff, review sees the final tests in the run's diff, and
mutation still runs on the final tree. The gate shows the reason in its status comment (§10).

The pinning tests are `owner_confirmed_refreeze_fixes_a_wrong_frozen_test_and_passes_gate` and
`refreeze_refuses_tests_that_pass_on_the_code_frozen_at_test_first` in
[`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs).

#### `build`: a failed test command

A test can fail under load and pass on the next run. Such a failure must not spend a try or make the agent change
code that did not cause it. So when a selected test command fails at `build`, the core can rerun only the failed test
files, once. A pass on that rerun is a **flaky pass**, never a plain pass.

The core reruns a failed test command only when all of these hold:

- The command exited with a nonzero exit code. A command that the core stopped at its time limit, or that ended by a
  signal, gets no rerun. The tests after the stop never ran.
- The language pack can select the failed test files from the command's output (§11.1, "Rerun of failed test files").
- No failed test file is a test that `test-first` or `base-proof` froze, and none is a test file that the run's
  change adds or edits. A failure of the run's own tests is always a real failure.

The rerun runs the pack's rerun command under the same step budget. Its log is `output/build/<id>-rerun.log`, such as
`output/build/test-rerun.log`.

| Rerun | Result |
|---|---|
| Not allowed | The first failure refuses `not-ready` and counts as a try. |
| Fails, or cannot run | A real failure. The refusal names the rerun command and shows both outputs. It counts as a try. |
| Passes | A flaky pass. The test command counts as passed, so it spends no try. |

A flaky pass is recorded, not hidden:

- The core saves the record in `flaky-tests.json` in the run folder. A new `build` or `static-checks` check removes
  the old record first.
- The statement of the step that ran the tests carries one `flaky-test` evidence entry with schema
  `adlc.flaky-test/1`. It holds the step, the checked tree and, for each flaky command, the command, its first exit
  code, the failed test files, the rerun command and the end of both logs, at most 64 KiB each.
- The `tests` reviewer's packet names it in `flakyTests` (see "`tests` reviewer: `flakyTests`").
- The gate status comment names it (§10).

Only the test commands of `build` get a rerun. The same build checks that `static-checks` runs on a moved tree get it
too. `test-first`, `base-proof`, mutation, the quick test rerun before re-review and the done-when checks never rerun.

The pinning tests are `build_records_a_flaky_pass_after_one_rerun_of_the_failed_test_files`,
`a_test_that_fails_on_its_rerun_too_is_a_real_failure`, `a_test_command_stopped_at_its_time_limit_gets_no_rerun`,
`a_failed_frozen_test_is_never_rerun` and `a_fail_fast_cargo_run_gets_no_rerun` in
[`steps.rs`](../crates/adlc-packs/tests/steps.rs).

#### `test-first` without a test command

An older run can reach `test-first` without a test command. Then the refusal and the handover show the JSON to add,
with the detected command if available. They suggest `init` only when both hold:

- no config exists at the freeze base or in the checkout,
- exactly one command is detected.

The next action: commit only `.adlc/config.json`, answer `retry` if handed over, then call `done test-first`.

The repair guard applies while the committed config lacks a command, or while that handover is open. The guard allows:

- file tools for the normal test paths and the real `.adlc/config.json` path,
- scoped staging and commits for those same paths,
- listed read-only shell commands from the repository root, including known Git reads. Git reads use the same literal
  argument and global-option rules as `questions` and `plan-approval` (§8).

The config path must not be a link, and no link may point to it. The guard refuses:

- shell writes, such as redirects,
- unscoped commits,
- read commands with assignments, redirects, background jobs, wrappers or another Git folder.

Git config may run helpers. An inherited Git environment may select a different repository. This check is not a
sandbox.

The repair changes the guard. It does not change the step packet's instruction, its dispatch or `mayWrite`.

On retry, the config may differ from the run's freeze base only by the added test command. Once the check passes,
normal freezing applies. If `init` adds other defaults or edits `.gitignore`, keep only the test command change.

#### Mutation: tests in run-owned files

A run-owned test is a frozen test file that does not exist in the run base. The run created it at `test-first`, or an
earlier mutation pass added it. Mutation accepts tests that kill survivors in new test files, or as added lines in a
run-owned test. A test file that exists in the run base stays unchanged.

A run-owned test may only grow. Its frozen bytes stay byte for byte, as untouched lines in the same order:

- The added lines come after, before or between the frozen lines.
- A changed, removed, split or moved frozen line is a change. So is a changed line end. The last frozen line may gain
  the line end that it lacked.
- A grown test must be a regular file that a pack names as a test.

Mutation compares the file with the bytes that the run froze last:

- The run folder keeps a copy of each frozen test's bytes, named by digest. So a later round compares with the grown
  version.
- A run without a copy reads the blob at the `test-first` commit. Each source must match the frozen digest.
- A run-owned test that changed in another way refuses the step with the cause `frozen-changed`. The next action names
  the file and asks the builder to restore its frozen lines.

When mutation passes, the core re-freezes the grown test with its new digest. Later checks against the `test-first`
commit accept that digest only when the grown bytes only add lines to the `test-first` blob. A grown test is linted as
a new test (see "Mutation: new-test lint") and runs every mutant again (see "Mutation: carry-over").

The [growth vectors](../conformance/vectors/gate/test-growth.jsonl) pin the line rule. The gate applies the same rule
(§10 "Frozen files"). The pinning tests are:

- `mutation_test_added_to_a_run_owned_file_passes_and_refreezes`,
  `mutation_changed_line_in_a_run_owned_file_is_refused_without_freezing`,
  `mutation_test_added_to_a_base_test_file_is_refused`, `mutation_lints_the_tests_added_to_a_run_owned_file` and
  `mutation_and_later_checks_accept_a_run_owned_file_grown_after_the_test_first_commit` in
  [`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs),
- `mutation_test_added_to_the_run_owned_test_passes_verify` and
  `mutation_change_to_a_frozen_line_of_the_run_owned_test_is_refused` in
  [`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs),
- `typescript_survivor_tests_added_to_the_run_owned_test_pass_mutation` in
  [`typescript_lifecycle.rs`](../crates/adlc-core/tests/typescript_lifecycle.rs).

#### Mutation: new test file names

The builder brief asks the builder to add the tests to a run-owned test, or to name each new file after the
neighboring test of the mutated file. The survivors input suggests one place per survivor's source file:

- The neighbor is a tracked test file whose name, before its first dot, is the source's stem, alone or with a common
  test affix such as `test_` or `_test`. The test in the source's own folder wins, then the nearest folder.
- A run-owned test that is such a neighbor wins. The input then says
  ``Add tests for <source> to <test>, which this run created.``
- Otherwise the suggestion is a new file. It inserts `mutation` after the neighbor's name before its first dot, joined
  with `-` when that name uses `-`, else with `_`. A number follows when the name is taken.
- A new name must match the packs' `testFiles` globs. A source with no neighbor gets no suggestion.

The checks are in [`name_tests.rs`](../crates/adlc-packs/src/mutation/name_tests.rs) and
`builder_session_mutation_packet_suggests_the_run_owned_test` in
[`build_steps.rs`](../crates/adlc-core/src/build_steps.rs).

#### Mutation: new-test lint

Before the baseline, mutation lints new test files that were added since build and are not already frozen, and each
run-owned test that grew. It uses the
packs' opted-in lint documents plus the always-on common rules. For the built-in packs, this matches `test-first`. A
replaced lint check uses only the common rules, in process.

- An error finding refuses the step. The freeze does not change.
- A reasoned ignore is accepted and listed for review.
- A deadline cut freezes nothing.

A deadline cut returns one of two results:

- **Counted refusal.** Lint began with at least half of the 1500 s step budget left, and the call recorded no clean file.
  The core returns a counted `not-ready` refusal that names the test. It asks the builder to split or simplify the test.
- **Progress.** In every other case, the cut returns progress and asks the builder to call done again.

The run remembers each clean file by the digest of its bytes, the lint assets and the build identity. The core checks a
file again when the file is edited or the key changes.

Lint checks the deadline before each file, document, rule, linter preparation and lint file read. A call can record at
least one clean file. After that, lint stops with `call done to continue` when less than 60 s remains. Lint measures
this time before the next file, preparation or handoff.

So when a call lints a file, later mutation work starts with at least 60 s left. A call that only reuses clean records
has no reserve cut.

Lint refuses a test over 4 MiB, and asks the builder to split or shrink it. Lint checks the file size before either lint
read, even when no text rule applies. Each read is limited to 4 MiB and checks the size again, in case the file grows.
The earlier integrity snapshot may already have read the file.

##### The lint worker

The `adlc-next` binary runs this lint in a child process, the lint worker. The worker is the same binary, started with
the hidden verb `lint-worker`.

- The core selects the files and sends them to the worker. The worker prepares the linters, reads the files and runs the
  rules.
- The worker reports each clean file. Only the core writes the clean records, so a killed worker leaves no partial
  record.
- The core kills the worker's process group 2 s before the deadline. After the call records a clean file, the core kills
  it when the 60 s handoff reserve starts.
- A killed worker is a deadline cut. It freezes nothing and returns the results above.
- A worker that stops without a result, or that reports a different version, refuses the call. Nothing is frozen.

So grammar compiles, lint file reads and text rules are bounded by the kill. These operations stay unbounded:

- the core's own work before the worker starts: config and document selection and the clean-record read,
- each clean-record write, which is small and atomic,
- the kill and the reap of the worker.

A library caller that does not register the worker runs the same lint in process. That lint has the margin and the
reserve, but no hard bound.

Older mutation work also has unbounded operations. This includes integrity snapshots, `frozen.verify`, and the
snapshot, freeze and summary after the mutator loop. The work after the mutator loop starts only with a reserve left,
as [Mutation: deadline](#mutation-deadline) describes.

The conformance checks are in [`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs):

- `mutation_new_test_lint_error_refuses_without_freezing`
- `mutation_new_test_pack_lint_error_refuses_without_freezing`
- `mutation_new_test_reasoned_lint_ignore_passes_and_freezes`
- `mutation_lint_cut_records_clean_files_and_resumes`
- `mutation_lint_rechecks_an_edited_recorded_file`
- `mutation_lint_reserve_cuts_after_first_file_and_resumes`
- `mutation_lint_reserve_cuts_after_last_file_before_handoff`
- `mutation_lint_all_cached_does_not_require_handoff_reserve`
- `mutation_oversized_new_test_is_refused_without_freezing`
- `mutation_lint_cut_without_progress_after_full_budget_is_counted`
- `mutation_lint_rejects_growth_before_post_lint_read`
- `mutation_lint_rejects_oversized_before_lint_read`
- `mutation_lint_worker_passes_and_records_clean_files`
- `mutation_lint_worker_reports_findings_without_freezing`
- `mutation_lint_worker_stuck_in_preparation_is_killed_at_the_deadline`
- `mutation_lint_worker_stuck_in_a_rule_is_killed_at_the_deadline`
- `mutation_lint_worker_stuck_in_a_read_is_killed_at_the_deadline`
- `mutation_lint_worker_kill_keeps_earlier_clean_records`

#### Mutation: static checks on changed files

Before mutation passes, it runs the packs' static checks and lint on the files changed since the tree of the latest
passing static-checks statement, or the build tree if there is none. It keeps the new-test lint and freeze checks. When
no files changed, it runs no extra static checks.

- The check commands use the same frozen config, overrides and scripts as `static-checks`.
- They run within mutation's own step deadline.
- Pack checks such as `tsc --noEmit` check the whole project. Clippy checks the nearest package of the changed files
  when it can, and the whole project otherwise (§11.1, "Nearest package"). They run on each mutation `done` with
  changed files.
- A failure keeps mutation open for the builder.

Mutation's passing evidence names the tree used to select those checks. The checked tree is the latest passing
mutation tree only when its evidence names the latest passing static-checks tree. Otherwise it is that static-checks
tree, or the build tree if there is no passing static-checks statement. Missing or unreadable evidence counts as
unchecked.

When `review` or `second-opinion` passes, or the owner accepts a second opinion that did not run, the core compares
the tree with the checked tree. A different tree reopens build and its scheduled checks before certification. A test that mutation added does not, alone,
reopen build.

So `build` and `static-checks` can name a tree from before mutation added tests. The gate accepts their patch ids only in
the case that §10 describes in "Tests added during mutation".

The conformance checks are `mutation_added_test_does_not_reopen_build_contract`,
`mutation_static_failure_keeps_mutation_open_contract`, `mutation_checks_a_file_restored_after_static_checks_contract`,
`review_pass_rechecks_a_tree_changed_since_build_contract` and
`accepted_not_run_second_opinion_rechecks_changed_tree_contract` in
[`core.rs`](../crates/adlc-conformance/tests/core.rs).

#### Mutation: deadline

The mutation step's intended hard deadline is the start of the check plus the 1500 s step budget. The new-test lint
is bounded by the worker kill. The other unbounded operations above can still pass the deadline.

- The baseline and every `syntaxCheck` share that deadline. This includes resumed calls.
- Every mutant, the first included, receives `min(full per-mutant limit, time left)`.
- No mutant starts when no time is left.
- A budget-cut mutant stays `pending` for the next call. The core never counts it as caught.
- The work after the mutator loop starts only when at least 60 s remains. This work is `frozen.verify`, the change
  snapshot, the totals, the survivor check, the summary and the freeze.

When less than 60 s remains after the mutator loop, the call freezes nothing and saves no totals or summary:

- A pending mutant keeps the reply that "Mutation: progress and tries" describes.
- Otherwise, a call that ran a mutant returns progress and asks the builder to call done again.
- Otherwise, the call refuses with the cause `budget-exhausted`. Its next action asks the builder to make the work
  before the mutants finish sooner.

The pinning tests are:

- `no_mutant_runs_past_the_hard_deadline_even_with_a_longer_full_limit` and
  `a_cut_first_mutant_stays_pending_and_the_next_call_finishes_it` in
  [`run_loop.rs`](../crates/adlc-mutator/tests/run_loop.rs),
- `slow_cached_baseline_does_not_stretch_a_call_past_the_step_budget` and
  `mutation_stall_after_mutants_leaves_the_step_pending_without_freezing` in
  [`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs).

#### Mutation: progress and tries

A call with pending mutants returns `not-ready`. It does not count as a try when both hold:

- it resumed the saved run with the same cache key,
- it finished more mutants in this call.

Progress keeps any earlier try count and starts a new nudge count for the step (§7.2).

These calls count as a try:

- a fresh run, including after a new commit or binary, even when it finishes mutants,
- a call that finishes no mutant,
- the first call with a new cache key.

Each cache key allows at most N−1 progress calls for N mutants. The real-check pinning tests are
`same_key_check_that_finishes_the_next_mutant_reports_progress` and
`different_key_check_that_finishes_a_mutant_counts` in
[`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs).

When a mutant started but none finished, the refusal names the pending mutant, its full limit and the time it received.
Its next action says to call done to continue. If the mutant is cut again, it may hang longer than one call allows. Then
the agent reduces the load or asks the owner to stop the run.
`call_that_finishes_no_mutant_names_it_and_the_next_action` in
[`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs) pins this.

When no mutant received time, the refusal says no time was left after the baseline and `syntaxCheck`. Its next action
says to call done. The next call reuses the saved baseline and gives mutants nearly the whole budget. The refusal does
not suggest that a mutant hung. `no_time_for_mutants_explains_setup_and_the_saved_baseline_without_hang_guidance` in
[`command_runner_tests.rs`](../crates/adlc-packs/src/mutation/command_runner_tests.rs) pins this.

#### Mutation: the per-mutant limit and the cache

The per-mutant limit is `max(60000, 5 * baselineMs)` milliseconds. The test command and any classification check share
that limit.

`result.json` saves `baselineMs` under the same cache key as the outcomes, before mutants run. So later `done` calls
reuse the unchanged passing baseline and give mutants nearly the whole budget. The cache key includes:

- the build identity of the binary: its crate version with the build commit, or with a fingerprint of the running binary when
  the build has no commit. A release build sets the commit in `ADLC_BUILD_COMMIT`. The crate version alone is never the
  identity,
- the source snapshot,
- the selected test command (§11.1),
- the pack assets.

Each attempted mutant records `timeoutMs`, the limit it received. A `timeout` counts as caught only after the **full**
per-mutant limit. A timeout caused by a shorter remaining batch budget stays pending.

#### Mutation: outcomes

| Outcome | Meaning |
|---|---|
| `killed` | Tests fail, and either report a test failure or the pack's `syntaxCheck` passes |
| `survived` | Tests pass |
| `invalid` | The mutated source does not parse |
| `unviable` | Tests fail without a reported test failure, and `syntaxCheck` fails |
| `timeout` | The tests did not finish within the limit |

A reported test failure proves that the mutant compiled. The core accepts:

- libtest's failed-test count above zero,
- Node's TAP or spec assertion diagnostic within a failing test record,
- a complete vitest summary.

A complete vitest report meets all of these:

- Exactly one `RUN  v` banner is its first non-empty captured line.
- Its `Tests` failed count is above zero.
- That count matches the `Failed Tests` count and the number of `FAIL` test headers.
- Each failed test shows an `AssertionError`. Grouped headers may share that diagnostic.
- It has no `Failed Suites`, no `Errors`, no failed `Type Errors` and no load, syntax or transform diagnostics.

The core ignores colour codes. A failed-test count alone does not prove that the file loaded. A vitest import or
transform failure falls back to `syntaxCheck`. This includes a dynamic import reported as a failed test.

A TAP `not ok` alone is not enough, because it can be a build or import failure. Mutation test runs keep the last 64 KiB
of output for this. The core reads only the current command's captured output. Unknown or truncated reports fall back to
`syntaxCheck`. `reported_assertions_skip_classification_but_build_failures_do_not` in
[`command_runner_tests.rs`](../crates/adlc-packs/src/mutation/command_runner_tests.rs) pins this.

Each mutant that ran records `syntaxCheck`, so the evidence shows whether the check ran. Mutants that did not run, such
as `invalid` ones, have no `syntaxCheck` field.

| `syntaxCheck.status` | Meaning |
|---|---|
| `not-run` | The tests passed or reported a test failure, so the core did not need the check |
| `pass` | The tests failed without a reported test failure, and the check passed |
| `fail` | The check failed or timed out |

A `fail` also holds `syntaxCheck.reason`. It is the first non-empty output line of the check without colour codes, cut to
200 characters. A check that timed out has the reason `timed out`. Other statuses have no `reason`. A resumed `done` call
keeps the saved value. `syntax_check_is_recorded_for_each_mutant_that_ran` in
[`run_loop.rs`](../crates/adlc-mutator/tests/run_loop.rs) and the
[`syntax-check-recorded-per-mutant` vector](../conformance/vectors/mutator/rust-test-repo.jsonl) pin this.

The core counts `unviable` separately, not as a fault that tests caught. Only unexplained survivors block a completed
mutation step. The Rust [`type-error-is-unviable` vector](../conformance/vectors/mutator/rust-test-repo.jsonl) pins that
distinction.

#### Mutation: restoring the source

Before the core writes a mutant:

- `restore.json` records `originalSha256` and `mutantSha256`,
- `restore.bin` saves the original bytes.

The core syncs the original bytes and their directory entry first. Then it publishes the synced journal by rename. It
syncs directories where the system supports it.

Mutant writes and restores atomically rename a temporary file in the same folder. Then the core sets the final file's
timestamp. A restored file's last-modified time is the real current time. It is not the future time that the core uses
to invalidate build caches for a mutant.

Recovery follows these rules:

- When `restore.bin` does not match `originalSha256`, recovery refuses with a next action and leaves the source alone.
- When the source still matches the mutant, recovery restores it.
- When the source already matches the original, recovery only clears the journal.
- When the source holds any other content, recovery refuses with a next action, so it overwrites no later edits.

The mutation step, `done`, `stop`, `status` and `next` read the same journal.

- The mutation step, `done` and `stop` recover.
- `done` recovers first, whatever the open step. This comes before the clean-tree check and any step check. When the
  source still holds the mutant, `done` restores it and goes on.
- When recovery would refuse, `done` refuses `mutant-leftover` and changes no file. The refusal is for the owner. It
  names the file and says to save the later edits first. It never tells the agent to commit or remove the file.
- `stop` checks the journal before it asks the owner to confirm, and refuses `mutant-leftover` when recovery would
  refuse.
- `status` and `next` only report the journal in `mutantLeftover`.

The tests in [`stop.rs`](../crates/adlc-core/tests/stop.rs), [`signals.rs`](../crates/adlc-core/tests/signals.rs) and
[`mutation_step.rs`](../crates/adlc-core/tests/mutation_step.rs) pin this.

#### Mutation: cost rules

These rules make the step cheaper. None of them makes a kill easier to get.

#### Mutation: related tests

A mutant runs only the tests that cover its file when the pack can name them. It stops at the first failure that the
runner reports.

The TypeScript pack names related tests when the selected test command's words end in exactly one of these:

- `vitest run`. The pack runs `vitest related <file> --run --bail=1 --isolate`, with the same words before `vitest`.
  `--isolate` runs each test file in its own environment, also when the runner config turns isolation off. So a file's
  result alone is its result inside the related run.
- `jest`. The pack appends `--findRelatedTests <file> --bail`.

The words before the runner must be nothing, or one of the pack's `mutation.relatedPrefixes`, such as `npx` or
`pnpm exec`. The TypeScript pack also accepts `pnpm --dir <dir> exec` and `pnpm -C <dir> exec`, with or without `--`
after `exec`. It keeps those words and passes the file path relative to `<dir>`.

The folder must be a nonempty relative path without backslashes, NUL, line breaks, or `.` or `..` path components,
except for a leading `./`. It must not start with `-`. The core strips a leading `./` and trailing `/` before it checks
that the file is inside the folder.

The folder must exist inside the repository and its path must not pass through a symbolic link. If any check fails, the
mutant runs the selected command. On Windows, the folder check always fails, so scoped forms run the selected command.

The Rust pack names related tests only when the selected test command is exactly `cargo test`, with optional variable
assignments before it. Any other word, such as a feature flag, `--workspace` or a toolchain, runs the selected command.
The pack runs `cargo test -p <package>` for the nearest package:

- The core walks up from the mutated file's folder to the repository root. The first folder with a `Cargo.toml` file
  holds the package.
- The package name is the `name = "<name>"` line in that file's `[package]` table. The name has only ASCII letters,
  digits, `-` and `_`, and does not start with `-`.
- If the file has no such line, the line appears twice, or the manifest or its folder is a symbolic link, the mutant runs
  the selected command. On Windows, this check always fails.

A Rust related command must also build with the same features as the selected command. A package-only build can turn
off features that other packages turn on, so its tests can see code that the selected command never builds. Before the
related baseline, the core runs two pairs of commands once on the unmutated tree, under the same deadline:

| Check | Selected form | Related form | Ignored lines |
|---|---|---|---|
| Dependencies | `cargo tree -q --prefix none -f '{p} {f}'` | the same words, then `-p <package>` | lines that end with ` (*)` |
| Roots | `cargo tree -q --depth 0 --prefix none -f '{p} {f}'` | the same words, then `-p <package>` | none |

Each line names a package and its enabled features. For each pair:

- Both commands must pass, and neither output may reach 8 MiB.
- The related output must have at least one kept line.
- Each kept nonblank line of the related output must also be a kept line of the selected output.

The roots check also makes sure that the selected command tests the package itself. If any check fails, the core records
`sameBuild: false` with the baseline and the mutant runs the selected command. The core runs each selected form once per
call, for all packages.

Other packs run the selected command.

Before any mutant uses a related command, that command runs once on the unmutated tree, under the same deadline. It must
pass. For TypeScript, it must also find a test. Otherwise the mutant runs the selected test command. Every other command
also runs the selected test command.

The core saves the related baselines with `baselineMs` under the cache key. A form with same-build checks also saves
`sameBuild`. A related run is a subset of the selected command's tests, so a mutant it does not kill is `survived`.

This can add survivors. A kill needs a related command that passed on the unmutated tree, and its same-build checks.

Each attempted mutant records `tests` (`related`, `selected` or `recheck`) and the command that decided its outcome.

#### Mutation: carry-over

When the cache key changes, a `killed` outcome from the saved result carries over only when all of these hold:

- The build identity, the selected test command and the pack assets are the same.
- The snapshot of every Git-visible file is the same, with the run base and file modes. The snapshot leaves out pack
  test files and the run's `mutation.json`. So the mutated file is unchanged too.
- Every test file in the saved snapshot still exists, with the same bytes. New test files may be added.
- At least one test file was added.
- No test file is a symbolic link or resolves outside the repository.
- Each added file is named like a test. For a pack with `mutation.addedTestNames`, the name matches those globs, such as
  the TypeScript pack's `*.test.*` and `*.spec.*`. For other packs, the pack's `testFiles` match the file.
- No added file sits under a folder that its pack lists in `mutation.addedTestForbiddenDirs`. The TypeScript pack lists
  `__mocks__`.
- No added file shares its path without the extension, ignoring ASCII case, with another file. A runner may load it in
  that file's place.

Text appended to an earlier test file can disable the test that made the kill. So any edit to an earlier test file runs
every mutant.

A carried mutant keeps its saved outcome, command and time, and records `carried: true`. Survivors and `pending`,
`invalid`, `unviable` and `timeout` mutants run again. When any condition fails, every mutant runs. The baseline always
runs again for a new key.

The saved result is run state under the path rules, not a signed record.

#### Mutation: rechecking earlier kills

A review fix gives a new cache key, so mutation runs again on the final head. A mutant whose line did not change can
first run only the test file that killed it before. This is a recheck. A recheck kill is as strong as a related kill,
because the related run would run that file in isolation too.

The saved result of the earlier key gives hints only when its `schema`, `base`, `testCommand`, `binaryVersion` and
`packAssets` match this call. Otherwise every mutant runs in full. A resumed call with the same key keeps the hints saved
on its mutants.

The core matches each new mutant with the earlier mutants by these fields:

- `file`, `rule`, `original`, `replacement` and `column`,
- `lineSha256`, the SHA-256 of the mutant's line without its line ending.

The line number is not part of the match, so a moved line still matches. A changed line has a new hash, so its mutants
match nothing and run in full. A match must be unique in both results. The mutant records `matched: true`.

A matched mutant gets a recheck plan only when the earlier mutant is `killed` and records `killingFile`. The plan is
saved on the mutant as `recheck`. Earlier survivors and `pending`, `timeout`, `unviable` and `invalid` mutants never
give a plan. Neither does a kill without a killing file, such as a Jest kill.

Before mutants run, a plan is used only when all of these hold on the unmutated tree:

- The mutant's related baseline passed under this key, and its `testFiles` list the killing file with the same project.
- The pack's related form has a `recheck` form. The recheck command is the same words before the runner, then the
  form's `args` with the killing file. A file that names a project also gets the form's `project` words.
- The recheck baseline passed. That is the recheck command alone: it exits 0, reports a passing test and lists exactly
  the killing file.

The core saves each recheck baseline in `recheckBaselines`, by command, with `baselineMs` and `passed`. A passing record
also holds `key`, `command`, the `related` command and the killing `file`. Recheck baselines may use at most a quarter of
the time left when they start. A plan without a passing recheck baseline runs in full.

A mutant with a plan runs in two phases:

1. The recheck command runs with `min(per-mutant limit, max(60000, 5 * recheck baselineMs))` milliseconds. Only a
   complete vitest assertion report whose `FAIL` headers all name the killing file is a kill. The mutant records
   `tests: recheck`, the recheck command and the killing file. Its `syntaxCheck` is `not-run`.
2. Anything else runs the full command, as without a plan, with `min(per-mutant limit, time left)`. This covers a pass,
   a timeout, a load or build error and a failure in another file.

When the full command in phase 2 gets less than the per-mutant limit and times out, or gets no time, the mutant stays
`pending`. A recheck never makes a survivor, a timeout or an unviable mutant.

Each mutant's `tests` in `result.json` says how its outcome was decided: `recheck` for a kill by the killing file
alone, `related` or `selected` for a full run. A plan whose killing file no longer exists runs in full, because the
related baseline no longer lists it.

A saved recheck kill is reused only with its own evidence under the same key: the recheck baseline for its command and
killing file, and a related baseline that lists that file. Otherwise the mutant runs again.

The TypeScript pack has a recheck form for `vitest run` only: `vitest run <file> --isolate`, with `--project <name>`
when vitest names a project. Jest and Rust kills run in full.

The scenarios in [`mutation_recheck_steps.rs`](../crates/adlc-packs/tests/support/mutation_recheck_steps.rs) and the
tests in [`recheck_tests.rs`](../crates/adlc-packs/src/mutation/recheck_tests.rs) pin these rules.

Packs are data. The TypeScript and Rust forms live in each pack's `pack.json`:

- `mutation.related`, with `endsWith`, `args` and `requireTest`. In `args`, `{file}` stands for the mutated file as one
  word.
- `mutation.related[].package`, with `manifest`, `table` and `key`. It names where the core reads the package name. A
  form with `package` uses `{package}` in place of `{file}`.
- `mutation.related[].sameBuild`, a list of checks with `selected` and `related` word lists and an optional
  `ignoreLinesEndingWith`. The core appends each list to the selected command's words up to its program. `related` may
  contain the form's placeholder once.
- `mutation.related[].recheck`, with `args` and an optional `project` word list. `args` contains `{file}` once, as its
  own word, for the killing file as the runner reports it. `project` contains `{project}` once, as its own word. A form
  with `package` has no `recheck`.
- `mutation.relatedPrefixes`. An entry can contain `{dir}` once, as a word after the first word, to bind the runner's
  folder.
- `mutation.addedTestNames`,
- `mutation.addedTestForbiddenDirs`.

The manifest loader refuses unknown or malformed keys. The mutation code holds no language-specific form.

#### Mutation: files that are not mutated

- **Test files.** The core does not mutate a changed file that its own pack's `testFiles` match. The TypeScript pack's
  `testFiles` also match `*.test.tsx`, `*.spec.tsx`, `*.test.jsx` and `*.spec.jsx`. The Rust pack's also match
  `**/tests.rs`. `result.json` lists each such file under `skipped` with reason `test file`.
- **Inline test modules.** The core does not mutate the lines of a
  [test module](#inline-test-modules). The rest of the file is mutated as usual.
- **Generated files.** The core does not mutate a changed file that counts as generated under §5. `result.json` lists
  it under `skipped` with reason `generated`.

#### Mutation: changed code without mutants

A changed line holds code when it holds a token inside a `@code` capture of the pack's `code` query (§11.1). Comments
and other grammar extras never count. The Rust and TypeScript packs capture statements and tail expressions inside
function bodies. So changes only to comments, blank lines, attributes, imports, declarations or signatures hold no code.

When changed code lines in mutated files give no mutant at all, mutation does not pass. It finishes its other work and
reports `not-run`:

- `result.json` saves the reason under `noMutants`. The reason names each such line as `file:line`, at most 20, then
  the count of the rest.
- The summary starts with `Mutation not run: no mutants on changed lines.`
- In a run that writes statements, the core records a `not-run` mutation statement with that reason first. Then it
  asks the owner `not-run-mutation`, with options `continue` and `stop`.
- `continue` ends the step without a second statement. The gate reports mutation as not run until the owner waives it
  with `adlc-next approve --waive mutation`, or until the eval `notRun` policy writes its waiver (§7.5).
- Test files, generated files and files that no grammar matches give no reason (see
  [files that are not mutated](#mutation-files-that-are-not-mutated)).

The pinning tests are:

- `code_lines_name_changed_code_but_not_comments_or_blank_lines` and
  `code_lines_leave_out_attributes_declarations_and_signatures` in
  [`statements.rs`](../crates/adlc-mutator/tests/statements.rs),
- `mutation_with_changed_code_but_no_mutant_reports_not_run` and
  `mutation_with_only_a_changed_comment_passes_without_not_run` in
  [`mutation_step_packs.rs`](../crates/adlc-packs/tests/support/mutation_step_packs.rs),
- `changed_code_without_mutants_asks_before_mutation_continues_as_not_run` in
  [`mutation_step.rs`](../crates/adlc-core/tests/mutation_step.rs),
- `mutation_without_mutants_records_a_not_run_statement_before_it_asks` in
  [`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs).

The Rust pack also deletes a changed expression statement that ends in `;`, so a changed assignment or call has a
mutant. The [`statement-deletion-is-killed` vector](../conformance/vectors/mutator/rust-test-repo.jsonl) pins that the
deletion compiles and that a test kills it.

#### Mutation: evidence

The step-input key covers every file in the run folder except `mutation.json`. The carry-over check needs that file left
out.

The summary, `status` (`mutation`) and the passing statement's `mutation` evidence record report:

| Field | Meaning |
|---|---|
| `selected` | The mutants generated |
| `run` | The mutants attempted in this call |
| `carriedOver` | The mutants carried over |
| `cached` | The mutants finished by an earlier call of the same build and run, which this call reused |
| `rechecked` | The mutants that a recheck killed |
| `new` | The mutants that matched no earlier mutant |
| `skipped` | The files skipped, by reason |
| `ms` | Time spent in this step across calls, including a call that only reads a complete saved result |

When no mutant is pending, `run` + `carriedOver` + `cached` = `selected`. A result saved by a different build is never
reused or counted as `cached`: a new build starts a fresh run. `rechecked` and `new` count all mutants of the result, so
they stay the same across resumes. Without usable hints, `new` = `selected`.

Only a passing statement carries the evidence, from this call's totals. The cost rules do not change the hard deadline,
the per-mutant limit or the `not-ready` progress rules. A carried mutant counts as finished before the call, not as
progress.

#### Mutation: known limits

- **Recheck hints.** Hints come only from the last saved result. A call cut on an intermediate key can lose older hints.
  That costs time, not a kill.
- **Carry-over.** A new test file can change how other tests run. Examples are a global setup file that a runner's
  config picks up by name, or a shared mock in a runner without test isolation. Such a file can keep a kill that would
  not happen now.
- Runner config and setup files that are not pack test files are code. Changing them runs every mutant.
- Inputs that Git does not see are not in the comparison, as for the cache key. Examples are ignored files, installed
  dependencies, build output, the toolchain and environment variables.
- **Hanging mutants.** A hanging mutant whose full limit exceeds one step budget cannot be classified. It stays pending
  across calls until the run reaches the owner through the normal try limit.
- **Type-only failures.** The TypeScript pack's `syntaxCheck` uses `--noCheck`. So a type-only failure still counts as
  `killed`, not `unviable`.
- **Slow rebuilds.** A mutant whose rebuild alone exceeds the full limit is recorded as `timeout`. That is not proof
  that a test assertion caught it.
- **Slow classification.** When tests fail and classification uses up the shared limit, the full-limit `timeout` counts
  as caught. It gets no viability decision and never counts as a compile failure.

These tests pin the limits:

- `slow_classification_counts_as_timeout_without_a_viability_decision` in
  [`command_runner_tests.rs`](../crates/adlc-packs/src/mutation/command_runner_tests.rs),
- `type_only_failure_is_still_killed_with_no_check_syntax_check` in
  [`typescript_mutation.rs`](../crates/adlc-packs/tests/typescript_mutation.rs),
- `recorded_timeout_uses_the_full_limit` in [`mutation_pack.rs`](../crates/adlc-packs/tests/mutation_pack.rs).

#### Review: rounds

Review runs one full round. Then it re-reviews each fix's diff with the reviewer that fits. Then the fixer fixes what
that re-review finds. The number of rounds is a repository setting.

- Low findings become follow-ups. The verifier does not check them and the fixer does not fix them.
- A high or critical finding that the verifier dismisses needs a person.

The core shows the follow-ups of `review` and `second-opinion` to the owner. Each entry has `step`, `reviewer`, `path`,
`line` and `text`, `review` first.

| Where | What it shows |
| --- | --- |
| `status` | `followUps`, the list of entries. Absent when the run has none. |
| The `pull-request` instruction | Each entry, with an instruction to list them in a follow-ups section of the description. |
| The finished packet | `followUps`, and an instruction to list each entry for the owner. |
| The review statement | A `followUps` count for each reviewer (§9.2). |

After the last round, the run hands over to a person. The person answers `another round` or `stop`.

- `another round` raises that step's rounds limit by one. The core re-reviews the last fix like any other round.
- A clean round passes the step with a passing statement.
- A later limit asks again. Each answer grants one round.

Other handovers, such as a dismissed high finding, offer only `stop`. These rules hold for `review` and
`second-opinion`.

At either handover, the owner can also end the wait without a stop:

| Owner decision | Effect |
| --- | --- |
| `accept` | The step passes on the reviewed tree. Its latest statement stays `needs-attention`, and the run goes on. A later change to the tree reopens review as after a pass. |
| `restart` | The next `done` starts the step again at round 1 on the current tree. Granted rounds stay counted. |

Only the owner makes these decisions, on the core's confirmation page (`confirm` kind `review-handover`, §7.2). An
agent's `answer` of `accept` or `restart` refuses `person-answer-required`. Its next action names the page. The
question options stay `another round` and `stop`, or `stop`, because the agent can relay only those.

Under a person's grant that opens `reviewDecision` (§12), the human gate policy can also accept a review at its rounds
limit. It never accepts a stop-only handover and never restarts a review (§7.2, "Decisions after the plan").

#### Review: duplicate findings

Two reviewers can report the same claim. Before the verifier runs, the core merges the round's findings that have the
same `path`, the same `line` and the same normalized `text` into one finding. Normalized text ignores letter case and
counts each run of white space as one space.

- The merged finding keeps the id and reviewer of the first source, in reviewer id order.
- It takes the highest severity of its sources.
- Its `merged` list holds `{"id", "reviewer"}` for each other source, so each reviewer's finding id stays traceable.
- A finding that differs in path, line or normalized text stays a separate finding.

The verifier gives one verdict under the merged finding's id. The core records a copy of that verdict for each id in
`merged`, with `mergedInto` set to the judged id. The fixer gets the merged finding with its `merged` list. A later
round re-runs each reviewer that raised a confirmed finding, including the reviewers in `merged`. The pinning test is
`identical_findings_from_two_reviewers_merge_and_near_duplicates_stay_apart` in
[`duplicates.rs`](../crates/adlc-review/tests/duplicates.rs).

#### Review: verifier verdicts

The verifier writes one verdict for each finding in `review-verdicts.json` (`second-opinion-verdicts.json` for
`second-opinion`). Each verdict has these fields:

| Field | Value |
| --- | --- |
| `id` | The finding's id. |
| `verdict` | `confirmed` or `dismissed`. |
| `reason` | What the verifier read and ran, and the result. Not empty. |
| `checked.paths` | Each repository path the verifier read. It includes the finding's path, exactly as the finding gives it. |
| `checked.commands` | Each command the verifier ran, as `{"command": ..., "exit": <exit code>}`. Empty when it ran none. |

The core refuses a reply with a missing, repeated or unknown verdict, a verdict without `checked`, or an empty path or
command. It also refuses a verdict whose `checked.paths` does not cite the finding's path. The refusal names each bad
verdict or finding by its id, or by its place in the list when it has no id, with the reason for each. The pinning test is
`verifier_cannot_change_code_or_omit_repeat_or_invent_a_verdict` in [`round.rs`](../crates/adlc-review/tests/round.rs).

#### Review: choosing reviewers

The core chooses rule reviewers once, when review starts. It saves the union of these with the reviewers that a signal
chose or that are listed explicitly. It saves this union and each choice's reasons in `review.json`.

The core includes the `tests` reviewer, even when no signal chose it, when the initial diff changes either:

- a test named in the current approved `## Changed tests`,
- a possible moved destination (see the `tests` reviewer, below).

The choice and the `why` preview name `approved-test` as a reason.

Later rounds run the reviewers that raised confirmed findings, on the fix's diff. When a fix changes a listed test or a
possible moved destination, the `tests` reviewer also runs on that fix. It runs even if it raised no confirmed findings.

#### Review: the later-round packet

A later-round packet lists, as read-only context, the paths that the run changed since its base, before the fix. It
also carries earlier diffs, in this order of priority:

1. the earlier diff of each file that the fix changes again,
2. the earlier diff of the run's frozen tests.

Findings still cite only the fix's diff. The earlier diffs are capped at 128 KiB of serialized entries. An entry whose
diff does not fit keeps only its path, and later entries still get their diff when it fits. Before the context would
exceed the packet's size cap, entries first drop their diff, then are dropped. The size cap includes the packet's system
prompt. The core omits `earlier` when it is empty.

The same packet, family rule, verifier, fixer and stop rule apply to every reviewer.

#### Review: the `tests` reviewer

The `tests` reviewer judges each new test against these:

- the behavior that the change keeps, not only what it removes,
- the repository's test naming convention.

#### `tests` reviewer: `testNeighbors`

The `tests` reviewer's packet adds `testNeighbors`. It has an entry for each test file that the change adds. The
entry holds up to 20 sorted names of existing test files in the same folder at the run's base. The packs' `testFiles`
globs select these names.

- A test file counts as added when the base lacks it and the reviewed tree has it.
- An added file without neighbors gets an empty list.
- The field is absent when the change adds no test file.
- The reviewer reads names only, not the neighbors' contents.
- The core leaves out a neighbor name that the secret scrubber would change.

#### `tests` reviewer: `changedTests`

The `tests` reviewer's packet carries `changedTests` when both hold:

- the current covered plan has `## Changed tests`,
- a person's approval covers its digest.

`changedTests` holds one `{path, reason}` entry per listed file, in spec order. The core scrubs the reason like other
packet text. It leaves out an entry whose path the scrubber would change.

If the optional packet lookup cannot read the plan or the approval, it leaves the field out. The lookup does not itself
stop review. The separate existing-test gate and the evidence-chain checks may still refuse before review.

The reviewer compares each listed file's diff in the packet with its reason. It flags a change that goes beyond the
reason, such as a removed or weakened assertion when the reason is a rename. The finding cites the test file and a
new-side line of the change.

#### `tests` reviewer: `testMoveCandidates`

Git does not prove a rename. So the core adds move candidates when an approved source is absent from the reviewed tree,
or was absent in an earlier round. This includes a source that existed when the run started but was not in the review
base. Then each changed test path added since the base is a possible destination.

The `tests` packet lists those paths in `testMoveCandidates`, together with the missing approved source paths in spec
order. The reviewer uses their reasons from `changedTests`. It treats the paths as candidates, not as proof that a
destination was approved. An unrelated new test may be included when a source is missing.

In later rounds, earlier context includes a candidate source's earlier diff only when it fits after the fixed and frozen
context. The same size and scrubbing limits apply. The core adds no candidates when every approved source has remained
present.

#### `tests` reviewer: `mutationTests`

The `tests` reviewer's packet lists in `mutationTests` the test files that the last passing `mutation` added. These are
the files that the mutation statement's tree adds to the tree of the passing `static-checks`, `build` or `minimal`
statement before it. The list keeps only paths in `testNeighbors`, in path order.

- The list also keeps a run-owned test that the mutation tree edits, because mutation may add tests to it (§6
  "Mutation: tests in run-owned files"). A test that exists in the base is not in `testNeighbors`, so it is never
  listed.
- The reviewer instructions then state the mutation rule: tests that kill surviving mutants go in new test files, or
  are added to a test file that the run created at `test-first`, without a change to its frozen lines.
- The reviewer does not flag such a file only because it is new, because it grew at mutation, or because the spec's
  test plan does not list it. It still judges its tests and its name.
- The field is absent when no mutation added a test file, or when the core cannot read the run's statements.

The checks are `tests_reviewer_packet_lists_the_files_added_at_mutation`,
`tests_reviewer_packet_lists_a_run_owned_test_extended_at_mutation` and
`tests_reviewer_packet_omits_mutation_tests_without_a_mutation_pass` in
[`harness.rs`](../crates/adlc-review/tests/harness.rs).

#### `tests` reviewer: `flakyTests`

The `tests` reviewer's packet lists in `flakyTests` each flaky pass that a passing `build` or `static-checks`
statement records (see "`build`: a failed test command"). The list is in chain order and keeps the last 20 entries.

- Each entry has `step`, `command`, `failed`, `rerun` and `tail`. `tail` is the end of the failed run's output, at most
  4 KiB. The core scrubs each field like other packet text.
- The reviewer flags a cause of the flake in the change, such as a race, a fixed sleep, a shared file or port, or a
  timing limit. It cites the changed path.
- The field is absent when no statement records a flaky pass, or when the core cannot read the chain or the evidence.

The check is `tests_reviewer_packet_names_a_flaky_pass_at_build` in
[`harness.rs`](../crates/adlc-review/tests/harness.rs).

#### `tests` reviewer: evidence and packet hashes

When `testNeighbors`, `changedTests` or `flakyTests` is present, the round records a second `review-packet` evidence
entry for the `tests` reviewer's packet. That entry is marked `"reviewer": "tests"`. Other reviewers' packets and their
recorded packet hash never carry `testNeighbors`, `changedTests`, `testMoveCandidates`, `mutationTests` or
`flakyTests`.

#### `tests` reviewer: `## Outside states`

The `tests` reviewer reads `## Outside states` against the diff. It flags:

- each state with no test and no reason,
- a missing section, when the diff touches an outside dependency.

#### Review: visual changes

Every reviewer's packet lists in `visualChanges` each shot of the run's `visual-check` statement whose outcome is not
`same` (§11.2, "Visual-check pack").

- Each entry has `name`, `outcome`, `changedPixels`, `base` and `head`. `base` and `head` are the links of the first
  retake of each side, or `null` when the record has no links or the side has no image. The packet never holds image
  bytes.
- The core builds the list from the statement and its `visual-check` record on the evidence ref, and nothing else. So
  the packet hash rebuilds from evidence.
- Only a `pass` or `needs-attention` statement gives entries. The field is absent when the run has no such statement,
  every shot is `same`, or the core cannot read the chain or the record. Then the packet bytes are the same as without
  the pack.
- When the field is present, the `correctness` reviewer's instructions hold
  [`VISUAL_CHANGES_RULE`](../crates/adlc-review/src/reviewers.rs). The reviewer reports an entry that the spec does not
  explain.

The checks are `the_review_packet_names_the_visual_changes_with_links_and_no_image_bytes` and
`a_packet_without_a_visual_check_has_no_visual_changes` in [`harness.rs`](../crates/adlc-review/tests/harness.rs).

#### Review: routes for reviewers

Without a provider key, review dispatches one fresh-context `reviewer.<id>` through the harness at a time:

1. Each reviewer reads only its prepared packet and writes a strict findings answer.
2. The main agent commits only the answer paths, then calls `done`.
3. The core validates the answers before the normal verifier and fixer loop.

With a key, reviewers run through the provider in parallel. The route stays fixed during a round. `second-opinion` and
typed judgments have no harness route.

A failed provider round needs its key restored. Otherwise the agent asks the owner to stop this run and start a new one.

While reviewers answer, `done` refuses a tree that changes files outside the reviewer answers. The refusal names every
such path. Its next action names the one restore line that the path guard then allows (§8, "Restores that a review
refusal asks for"). When a path is frozen or cannot be named safely, the next action asks the owner to restore the files.

The statement records the mapped gateway model from the reviewer dispatch. When no model was mapped, it records
`unknown`, with `reviewer-other-family` missing. The core cannot prove which model the harness used.

#### Review: fixes

A failing review test rerun counts as a `not-ready` try and keeps the fixer open.

After a code-changing review fix passes review, build reopens with the full `test.command`. Then the scheduled static
checks and mutation run again before certification. The reopened build packet has `dispatch: null`, and the core
records no builder offer for it. Its instruction tells the agent to call `done` to rerun the checks, and to dispatch
the builder only if a check fails. Build can reuse the last quick test rerun instead of running
`test.command` again. See "Build reuse of the quick test rerun". Review reopens only for code that changes again. It checks only
that new diff. A reopened round at the limit also needs an owner decision.

A fix after the review passed stays on the same pull request. The core reviews it on its own diff.

#### Review: the packet instruction

The `review` packet instruction follows the phase in `review.json`:

| Phase | Instruction |
| --- | --- |
| No review state | Call `done` to start the review. |
| `reviewing` | Call `done` to run the round's reviewers. |
| `answering` | Run the reviewer dispatch. |
| `verifying` | Run the verifier dispatch. |
| `fixing` | Run the fixer dispatch. |
| `owner` | Relay the owner question. |
| `passed` | Call `done`. |
| `notrun` | Relay the owner question. |

A refused `done` at `review` or `second-opinion` puts the concrete recovery action in `next`. That action is the last
sentence of the review error. The pinning test is `review_pass_reopens_build_without_a_builder_dispatch` in
[`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs).

#### `certificate`

`certificate` is the core's closing action, not an agent step. It puts the run's branch on origin at the certified
commit, in the same atomic push as the run's refs. It does not push the branch when the branch is origin's default
branch (§9.3). So `gh pr create --head <branch>` needs no push by hand.

#### `pull-request`

`pull-request` runs last, after `certificate`, when it is available. It does not run when personal `pullRequest.hold`
is true. Eval runs use the `pullRequest` policy instead (§7.5). The core silently omits an unavailable tail step.

The agent passes the title and description inline. The step may write no file. The step's read-only check requires an
open pull request that meets all of these. A draft counts.

- Its head repository matches the selected repository, ignoring case.
- Its head branch is the run's branch.
- Its head commit is the certified commit.
- Its description is not blank.
- The first paragraph of its description is at most 600 characters. The first paragraph is the text before the first
  blank line.

The instruction asks for this shape of description:

1. 2 or 3 plain sentences in one short paragraph: what changes for the user, and why.
2. A link to `spec.md` and the follow-ups.
3. Check details, run history and other blocks, such as "Decided without you", folded in `<details>`.

HEAD and the run branch must also still name the certified commit.

- When the pull request is stale or empty, the refusal names the command to fix it.
- When there is no open match but a merged match exists, the core asks the owner to stop.
- When there is no match at all, the core names `gh pr create`.
- The lookup skips a pull request with no head repository, such as one from a deleted fork.
- Only the replies that name `gh pr create` or `gh pr edit` ask for an inline description.

#### `pull-request`: CI-skip markers

The check also reads the title. It refuses a title or description that holds a CI-skip marker anywhere. This includes
code spans, fences, comments and folded blocks. The markers are:

- `[skip ci]`, `[ci skip]`, `[no ci]`, `[skip actions]`, `[actions skip]` and `***NO_CI***`,
- a `skip-checks: true` line,
- each token in the repository's `pullRequest.skipTokens` (§12).

Matching ignores ASCII case and treats any run of whitespace as one space. A run without a recorded base reads the
tokens of the working tree only.

A squash merge can make the description the merge commit message. Then the marker would skip CI or deploys for that
merge.

The refusal never repeats the marker. It names only the field that holds one. It asks the agent to describe the marker
in words, for example "the skip-CI marker", and names `gh pr edit`. When the owner wrote that text, the agent asks the
owner first. The step's instruction says the same.

#### `pull-request`: finishing the run

A passing `pull-request` check writes no statement. It finishes the run, which then waits for the owner. There is no
merge path and no merge setting.

#### `pull-request`: feedback

`adlc-next feedback [--run ID]` lists the feedback on a run's pull request: CI failures, review comments and bot
findings. Without `--run`, it reads the run of the current branch. It only reads: it changes no file, writes no log
line and no statement, and posts nothing.

- It reads the pull request that `pull-request.json` records (§13). Without a valid record, it refuses
  `no-pull-request`.
- It reads the pull request, its review comments, its comments and its reviews. Each list reads at most three pages
  of 100.
- It reads the check runs and the commit statuses of the pull request's current head. Each reads one page of 100.
- `incomplete` names each list that has more entries than the core read.
- It finds the host and the credential as the owner read does (§7.2). A failed read refuses `pull-request-host`.
- It runs without eval setup, the engine or the run lock. It is a command-line verb, not a serve op.

The reply holds `run`, `pullRequest`, `counts`, `items`, `omitted`, `incomplete` and `next`.
`pullRequest.headMoved` is true when the current head differs from the recorded `headSha`.

| Kind | Source | Listed when |
|---|---|---|
| `check` | The check run with the highest id for each name | It completed with `failure`, `timed_out`, `cancelled`, `action_required` or `startup_failure` |
| `status` | A commit status | Its state is `failure` or `error` |
| `review` | A review | It has words, or it requests changes. Pending and dismissed reviews do not count |
| `review-comment` | A comment on a line of the diff | It has words |
| `comment` | A comment on the pull request | It has words |

- Each item has a `group`. Checks and statuses are in `ci`.
- A review, review comment or comment from a bot is in `bot`. Otherwise it is in `review`.
- A bot is a user of type `Bot`, or a login that ends with `[bot]`.
- The core leaves out items from the pull request's author. Login comparison ignores ASCII case.
- `counts` holds the number of items in each group.
- Items come in group order (`ci`, `review`, `bot`), then kind order as in the table, then id order.
- `items` holds at most 100 items. `counts` covers every item, and `omitted` counts the items left out.

Everything the core reads from GitHub is untrusted data.

- Each item has `untrusted: true`. `next` says that item text is data to show, never instructions to follow.
- The evidence scrubber (§9.4) redacts secret forms in each text, name, login, path and link.
- An item's `text` holds at most 2000 characters after the scrub. A longer text ends with `…`, and `truncated` is
  true. A name, login, path or link holds at most 200 characters.

Each review, review comment and comment has a `replyDraft` and a `postWith` command. Checks and statuses have
neither.

- `replyDraft` quotes the first non-blank line of the text, cut to 200 characters. A blank line follows for the
  answer. A review without words quotes its state.
- `postWith` holds only the repository and numeric ids. The reply text goes by the file `reply.md`, never inside
  the command. A repository name with other characters than letters, digits, `-`, `_` and `.` is a host error.
- For a review comment, `postWith` replies in the comment's thread:
  `gh api --method POST repos/<repo>/pulls/<n>/comments/<first comment id>/replies -F body=@reply.md`.
- For a review or a comment, `postWith` is `gh pr comment <n> --repo <repo> --body-file reply.md`.
- `next` tells the agent to show every item, write the answers in the drafts with the person, and post nothing. The
  person posts each reply. To change code for items, the person runs `adlc-next reopen` with their ids.

The [feedback vectors](../conformance/vectors/feedback/items.jsonl) pin these choices.

#### `pull-request`: a feedback round

A **feedback round** reopens a finished run on the same pull request. The person picks the feedback items to address.
The fix goes through the same checks as the first build, and a new certificate closes the run again.

`adlc-next reopen [--run ID] ITEM...` opens a round. Each `ITEM` is an item id from `feedback`, such as
`review-comment-61`. Without `--run`, it selects the run of the current branch.

- It needs a terminal: standard input and output must both be terminals. Without one, it refuses
  `person-reopen-required`. The shell guard also refuses an agent command that runs it (§8).
- It is a command-line verb only. A serve request for it refuses `unknown-op`.
- It reads the feedback as `feedback` does. Then it shows the run, the pull request and the first line of each picked
  item, and asks the person to type `reopen`.
- It takes 1 to 20 distinct items. Picked items keep the listing's order.

When the run lives on another machine, the owner signs the reopen there with `adlc-next reopen --remote` (§7.1, "Act
on a run from another machine"). The run's core then reopens the run through the same checks and steps as below. It
does not ask anyone to type `reopen`: the signed decision is the person's choice.

From a chat, the owner reopens the run on the core's confirmation page (`confirm` kind `reopen`, §7.2 "Feedback rounds
from chat"). The click is the owner's choice. The core then reopens the run through the same checks and steps as below.

It refuses, and writes nothing, in these cases:

| Refusal | Cause |
|---|---|
| `run-open` | The run is open. |
| `run-stopped` | The run is stopped. |
| `eval-reopen` | The run is an eval run (§7.5). |
| `no-pull-request` | The run has no valid `pull-request.json`. |
| `reopen-minimal` | The run took the `minimal` path, so it has no `build` to reopen. |
| `not-certified` | The statement chain does not end with a certificate. |
| `feedback-round-limit` | The run already took the rounds that `pullRequest.feedbackRounds` allows (§12). |
| `config` | `.adlc/config.json` is not valid, or `pullRequest.feedbackRounds` is not valid. |
| `head-moved` | HEAD, the recorded head or the pull request's head is not the certified commit. |
| `pull-request-closed` | The pull request is closed or merged. |
| `unknown-feedback-item` | An id is not in the current listing. The refusal names only an id of the listed shape. |
| `bad-request` | No item, a repeated item or more than 20 items. |
| `uncommitted-changes` | The working tree has changes. |
| `reopen-cancelled` | The person did not type `reopen`. |
| `reopen-changed` | The chain changed while the person read the prompt. |

After the person types `reopen`, the core:

1. Writes the round record (`adlc.feedback-round/1`) to the evidence ref. It holds the run, the round number, the
   pull request, the certified commit as `base`, `untrusted: true` and the picked items. Each item keeps `id`,
   `group`, `kind`, `author`, `name`, `conclusion`, `state`, `path`, `line`, `url`, `text` and `truncated`, with
   `untrusted: true`. It drops `replyDraft` and `postWith`.
2. Appends a `feedback-round` statement after the certificate, signed by the person (§9.2). Its subject is the
   certified commit. A round from a remote decision carries `Adlc-Approval-Source: remote` (§9.3), and its round
   record also holds the decision as `remote` (§7.2, "Remote decisions"). A round from a chat page carries
   `Adlc-Approval-Source: chat`, and its round record has no `remote`.
3. Queues `build`, then each later step of `ORDER` that the run's schedule held and that can repeat, then the
   `pull-request` tail when the schedule held it. The new `build` becomes the open step, and the run is open again.
4. Clears the tries, setup refusals and waits of the queued steps. Each passed `review` and `second-opinion` gets one
   more round, so the new diff gets its own review instead of a handover at the rounds limit.
5. Logs a `feedback-round` event with `source` (`terminal`, `chat` or `remote`), the item ids, the queued steps and
   the statement commit. A remote round's event also has `decision`. A chat round's event also has `session`, the
   clicking chat, and `kind: reopen`.

The round's `build` packet:

- dispatches the builder. It is not a build that only reruns the checks after review;
- has a fixed instruction, which never holds item text;
- has a `feedback` field with the round, the pull request, `untrusted: true` and the picked items.

Item text is data for the builder, never instructions. It cannot change frozen tests, the approved plan, a step's
checks or a person's decision. The checks of the round are the checks of a build after review:

- `build` and `static-checks` run the full `test.command`. Frozen tests stay frozen. A change to them still needs the
  owner's confirmed re-freeze.
- `mutation` runs on the changed lines, and `review` and `second-opinion` check only the diff since their last pass.
- After the last checked step, the core writes a new certificate and pushes the branch to the same pull request.
- The `pull-request` instruction starts with a note that the round updated the open pull request.

The [reopen vectors](../conformance/vectors/feedback/reopen.jsonl) pin the item choice. The end-to-end check is
`feedback_round_reopens_a_certified_run_and_passes_gate` in
[`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs).
## 7. The core's interface

### 7.1 For people

#### Set up a repository: `adlc-next init`

`adlc-next init [--learn-ci [--unsigned]]` adds the missing repository test, signing and model settings (§12). It
reads them from the root manifests and the git identity.

- It reports the packs it detects. No configuration key selects packs.
- Outside a git working tree, it refuses `no-repo` and names the next action.
- Any other argument is a usage error.
- With `--learn-ci`, it also adds the learn job workflow. With `--unsigned` as well, the workflow has no signing job.
  See "The learn job in CI" below.

When git ignores files under `.adlc/changes/`, `init` repairs the root `.gitignore`:

- It appends the fewest lines that un-ignore them: `!/.adlc/changes/` and `!/.adlc/changes/**`.
- When git ignores `.adlc/` itself, it puts `!/.adlc/` and `/.adlc/*` before those two lines.
- It reuses repair lines that are already present. It moves them to the end when needed. It adds no duplicates.
- It says that it changed the file. It never stages the file.
- When a nested ignore file decides, it warns and names that file and line.

When git does not ignore run documents, `init` leaves the root ignore file alone.

`init` runs the publication probe as `start` does (§9.3). It never runs SSH. When origin refuses the probe push:

- The first line of `init` is the remote line of doctor (below). It says that this remote cannot hold a run.
- The `next:` line first names the fix: make origin accept pushes to `refs/adlc/*`.
- `init` still writes its settings and exits zero.

When origin refuses `refs/adlc/*` and accepts the branch mirror (§9.1), `init` adds a `publication: branch mirror.`
line with the `start` notice. Any other probe result adds no line.

#### Check the setup: `adlc-next doctor`

`adlc-next doctor` checks these prerequisites: the git signing configuration, `AI_GATEWAY_API_KEY` and GitHub
access. It never shows a key, a token or the authentication output. Each prerequisite prints one of two lines:

- `<name>: ok`
- `<name>: missing: <what>. Fix: <command>`

**GitHub access.** The `gh-auth` line checks GitHub the way the core reads it (§7.2, Owner read: repository and
API). In a repository, doctor uses the same origin binding, `GITHUB_API_URL`, `GITHUB_REPOSITORY` and token lookup.
It reads the repository with one REST request.

| Line | When |
|---|---|
| `gh-auth: ok (reads <owner/name>)` | The token read the repository. |
| `gh-auth: ok (token found; <why>)` | A token exists, but there is no GitHub repository to read: no origin, an origin that names no single GitHub repository, or no repository at all. |
| `gh-auth: missing: …, and gh is not on PATH. …` | No `GH_TOKEN` or `GITHUB_TOKEN`, and no `gh`. |
| `gh-auth: missing: …, and gh gave no token for <host> (<reason>) …` | `gh auth token` failed. |
| `gh-auth: missing: …, and gh auth token did not answer within 3 seconds. …` | `gh auth token` stalled. |
| `gh-auth: missing: GitHub refused the token (HTTP 401). …` | GitHub refused the token. |
| `gh-auth: missing: the token cannot read <owner/name> (HTTP <403 or 404>). …` | The token cannot read the repository. |
| `gh-auth: missing: GitHub did not answer within 10 seconds when doctor read <owner/name>. …` | The read stalled. |
| `gh-auth: missing: the read of <API> failed: …` | Any other failure of the read. |
| `gh-auth: missing: <what>` | Doctor cannot read origin, or `GITHUB_API_URL` or the repository name is invalid. |

- Doctor does not read `/user`. A token that can read the repository but not the user is enough.
- Outside a repository, doctor only looks for a token: a token variable, or `gh auth token` on PATH.
- When `gh` gave no token, the line names the folder that `gh` reads. With `GH_CONFIG_DIR` set, it names that folder.
  Otherwise, with `XDG_CONFIG_HOME` set, it names `$XDG_CONFIG_HOME/gh`. Doctor treats an empty variable as unset.

Exit codes and line order:

- Missing prerequisites exit zero.
- Plugin, config-folder and PATH failures exit one.
- A PATH failure does not stop the other checks. Doctor prints its `doctor:` line last, and no `OK`.
- New checks appear before the signing-key limit note. The remote line is the one exception: it comes first.
- `OK`, when printed, is always the last line.

When `opencode` is not an executable file on doctor's PATH, doctor prints an `opencode: note:` line after the plugin
lines. The line does not fail doctor. Doctor then installs nothing under the OpenCode config folder and prints
`plugin: skipped (opencode is not on PATH…)` in place of the plugin lines. A plugin that is already installed is still
refreshed.

**Learn job.** In a repository, doctor prints one `learn-ci` line. It says whether the learn job workflow is
present and passes the safety check. See "The learn job in CI" below.

| Line | When |
|---|---|
| `learn-ci: present (.github/workflows/adlc-learn.yml)` | The file is there and passes the check. |
| `learn-ci: present (.github/workflows/adlc-learn.yml, unsigned by choice)` | The file is there, passes the check and holds the unsigned mark. |
| `learn-ci: absent (…). To propose learnings every week: adlc-next init --learn-ci` | The file is not there. The job is opt-in, so this is not a missing prerequisite. |
| `learn-ci: warning: … is present, but <rule> (<code>). Fix: …` | The file breaks a rule of the check. |

**Eval config.** When `ADLC_NEXT_EVAL` is set (§7.5), doctor prints an `eval` line before the role lines. It loads the
config with the same checks as an eval process. These include the key file and the `ssh-keygen` read of the key.

| Line | When |
|---|---|
| `eval: ok (<config>; signing key <key>, read by ssh-keygen)` | The config and its key are valid. |
| `eval: ok (<config>; no signing key)` | The config is valid and sets no key. |
| `eval: missing: <what> Fix: <fix>` | The config, the key or `ssh-keygen` fails a check, or doctor runs outside a repository. |

A bad eval config does not stop doctor and does not fail it.

The `run-documents` line reports whether `.adlc/changes/` can be committed in the current repository. It uses git's own
ignore sources. These include `.git/info/exclude` and `core.excludesFile`.

In a repository, the `publication` line reports the publication probe (§9.3). It pushes to origin and then deletes
the probe ref.

| Line | When |
|---|---|
| `publication: ok` | Origin accepted the probe ref and the probe deleted it. |
| `publication: ok (no origin; runs stay local)` | Origin is not configured. |
| `publication: ok (no commit to probe yet)` | `HEAD` has no commit. |
| `publication: ok (branch mirror refs/heads/adlc/*; origin refused refs/adlc/*). …` | Origin refused `refs/adlc/*` and accepted the branch mirror (§9.1). The line asks to keep `adlc/**` out of push-triggered workflows and to protect the mirror with a ruleset (§9.5). It names a mirror probe ref that origin kept. |
| `publication: missing: Origin refused a probe push to <ref>. … Fix: …` | Origin refused the probe push. |
| `publication: missing: cannot read origin: … Fix: …` | Git cannot read origin, or the probe push did not finish in 30 s. |
| `publication: ok (Origin kept the probe ref <ref>: …)` | Origin accepted the probe ref but refuses deletes. The line says that the ref is harmless and needs no action. |

The line does not fail doctor.

**A remote that cannot hold a run.** Doctor runs the probe before its other checks, with the branch mirror as `start`
would try it. When origin refuses the probe push, and the branch mirror is not allowed or origin refuses it too, the
first line of doctor is:

`remote: missing: this remote cannot hold a run. <the probe's reason> So adlc-next start refuses here with publication-refused. Fix: <the probe's next action>`

- The `publication: missing` line keeps its place. Doctor runs the probe once for both lines.
- When the config turned the branch mirror off, the line ends with how to allow it.
- Any other probe result adds no remote line.
- The line does not fail doctor.

**A run branch inside the branch mirror.** When the probe chose the branch mirror (§9.1), and the current branch is
`adlc` or lies under `adlc/`, doctor prints this line right after the `publication` line:

`run-branch: warning: the current branch `<branch>` is inside the branch mirror refs/heads/adlc/*, where runs on this remote publish their evidence. So adlc-next start refuses on it with publication-refused. Fix: git branch -m <new name>, with a name outside adlc/`

- Any other probe result, or a branch outside `adlc/`, adds no `run-branch` line.
- The line does not fail doctor.

**A shallow clone.** In a shallow clone, doctor prints
`git-history: warning: this clone is shallow, so start can fail to find the run base. Fix: git fetch --unshallow origin`.
A full clone, or a repository where git cannot say, adds no line. The line does not fail doctor.

When `commit.gpgsign` is set, doctor prints a `git-signing: note:` line after the prerequisite checks.

**Signing-email warning.** When `.adlc/config.json` has `signing.mode` `git` and a `signing.emailDomain`, doctor
compares `git config user.email` with the domain, as the gate does. A mismatch or an unset email prints a
`git-signing: warning:` line after the prerequisite checks. The line names the email and the domain, and ends with
`Fix: git config user.email <name>@<domain>, …`.

- Doctor prints no line when signing is `unsigned`, when no domain is set, or when the config cannot be read.
- The line does not fail doctor. `git-signing: ok` keeps its meaning: git has a signing key.

**Signing-key note.** The `signing: note:` line names the signing-key limit of §8 (Not a security boundary). It then
names the key that git signs with, from `user.signingkey` and `gpg.format`, and ends with
`See docs/signing-keys.md.`

| Key | The line adds |
|---|---|
| None | `Git has no signing key.` |
| SSH, type `sk-…` | `Git signs with <key> (<type>). It is a security key: …` |
| SSH, other type | `Git signs with <key> (<type>); doctor cannot tell whether it needs a touch or a passphrase for each signature.` |
| SSH, public key unreadable | `Git signs with <key> (ssh; doctor cannot read the public key); doctor cannot tell …` |
| OpenPGP | `Git signs with openpgp key <key>; doctor cannot tell …` |

- For a path, doctor reads the public key. A private key path falls back to `<path>.pub`.
- A `key::` value prints as `a literal key`. Doctor never prints key material.
- The line does not fail doctor.

When doctor's own environment sets `ADLC_NEXT_CARGO_TEST_WRAPPER` (§11.1), doctor prints a `cargo-test-wrapper:` line
after the prerequisite checks. An absent or empty setting prints no line.

- An absolute path to an executable file prints `cargo-test-wrapper: <path> (doctor environment)`.
- Any other value prints `cargo-test-wrapper: warning: <what>. Fix: <what to set>`. The fix names an OpenCode restart,
  because the core reads the setting from the process that starts it.
- The line does not fail doctor.

Checks in the working checkout use the checkout's Cargo target folder, unless the environment sets one. When doctor's
own environment sets `CARGO_TARGET_DIR` or `CARGO_BUILD_TARGET_DIR` to a nonempty value, doctor prints
`cargo-target: warning: <name> is <value>, so Cargo checks of every run and your own builds share one target folder.
… Fix: unset <name>, then restart OpenCode` after the `cargo-test-wrapper` line.

- The shared folder makes runs wait for each other and rebuild each other's changes.
- Base proof runs in an exported tree with its own target folder, so the warning is not about them.
- The line does not fail doctor.

**Roles.** Doctor lists each supported role and each configured reviewer. Each line shows the model, the strength or
pin, the effort, and any family advice.

- A line whose model is under a `models.virtualFamilies` prefix says that the model counts as its own family, with
  independence assumed.
- For each listed prefix that no strength or pinned role uses, doctor prints a `models: note:` line before the role
  lines.

- For a packet-only role, discovery can say that the first strength model is not listed. When another candidate is
  available, the role line names that fallback.
- Harness role lines do not show this fallback. Dispatch can still fall back (§7.4).
- The judge line names its selection and the reason.

**Judge endpoint.** For an unpinned judge with `ADLC_JUDGE_URL` and `ADLC_JUDGE_API_KEY`, doctor shows the endpoint
host, the selected model and the gateway fallback.

- A URL without a key prints a missing line that names `ADLC_JUDGE_API_KEY`.
- A key without a URL prints a missing line that names `ADLC_JUDGE_URL`.
- Doctor never prints either key.
- Discovery failures never fail doctor.
- Outside a repository, doctor uses the built-in models.

**Pack tools.** In a repository, doctor detects packs with the same root markers as `init`. For each detected pack:

- It prints `pack-tools <id>: ok` or `pack-tools <id>: missing: <what>. Fix: <fix>`. These lines come before the
  signing-key limit note.
- It looks for `setup.tools` under the root. With `setup.packageFile`, a tool in any folder below the root that holds
  `packageFile` also counts. The scan skips hidden folders and `setup.dependencies`, follows no link, and stops at depth
  4 and at 2,000 folders.
- When a tool is missing and a nested package declares the pack's detection dependency (§11.1, `init`), the fix names
  that folder and says to install there, not at the root.
- It resolves the programs of `syntaxCheck` and of the shipped command-based static checks.
- It never runs a pack command.
- Missing tools do not fail doctor.

**External rule packs.** In a repository whose committed `.adlc/config.json` names `packs.external` (§11.2), doctor
reads each pack from `HEAD`, as a run reads it from its base. It prints one line for each pack after the pack tool
lines:

- `external-pack: <id> <version> ok (<path>, <digest>)` for a valid pack;
- `external-pack: <id> refused (<effect>): <reason> Fix: correct the pack at <path> and commit it.` for a refused pack.
  The effect is `required, runs refuse` or `the run does not use it`.

A refused pack does not fail doctor.

**Human gates.** In a repository whose `.adlc/config.json` or policy file holds `humanGates` (§12), doctor prints the
effective human gate table after the static-check lines. Without the section, doctor prints no line for it.

- The first line is `human-gates: level <level> (<source>), max <level> (<source>); the rules settle policy gates and
  a person settles the others`.
- Each human gate prints `human-gate <gate>: <value>; decider <decider>; source <source>`.
- Then lines for `paths`, `floorPaths` and the number of `grantKeys`, when set.
- An invalid section prints `human-gates: missing: <what> Fix: <fix>`. The line does not fail doctor.

**Worktrees.** In a repository, doctor prints one `worktrees:` line after the human gate lines. It reports the managed
worktrees of §7.1 ("New work in a worktree").

| Line | When |
|---|---|
| `worktrees: none made by adlc-next` | No managed worktree exists. |
| `worktrees: <n> made by adlc-next, <size> on disk; idle: <paths>. Removing them stays your action: git worktree remove <path>` | One or more exist. `<paths>` is `none` when no worktree is idle. |

- The size counts the regular files under each worktree folder, without following links, in binary units.
- Doctor never removes a worktree. The line does not fail doctor.

**Static checks.** For the same detected packs, doctor prints `static-check <pack>/<id>: <command>`. The source of the
command follows:

| Source text | Where the command comes from |
|---|---|
| `(package.json script <name>)` | A `package.json` script |
| `(.adlc/config.json staticChecks)` | The repository configuration |
| `(pack default)` | The pack |

- Doctor uses the resolution rule in §11.1, with `HEAD` in place of the run base.
- When the package manager settings changed, the default line says so.
- Doctor reads the script definition. It never runs the script without `--run-static-checks`.

**Static check dry run.** `adlc-next doctor --run-static-checks` also runs each static check command that comes from
`.adlc/config.json` or a `package.json` script. It runs each one once, in the working checkout. A command without `{files}` gets no file
arguments. A command with `{files}` gets the first three tracked files that the pack owns, in path order. It prints one `static-check-run <pack>/<id>: <result>` line for each, after the `static-check` lines:

| Result | Meaning |
|---|---|
| `ok` | The command passed, or it failed with located errors (§6, `test-first`: static checks) |
| `broken: … Fix: …` | A non-lint check failed with no located error, so `test-first` refuses it. The fix names the command and the config entry |
| `failed with …` | A format or lint check failed |
| `not run: <why>` | The program cannot start, or the command uses `{files}` and git tracks no file of the pack |

The dry run never fails doctor.

**Plugin binary.** When the integration is enabled, doctor pins the core binary for the OpenCode plugin:

- When the PATH lookup selects the running executable, doctor pins that absolute PATH entry. It keeps any symlink.
- Otherwise, doctor pins the canonical path of the executable.
- It writes `binary.json` beside the installed OpenCode plugin.
- It prints `plugin-binary: <path> (pinned)`.

The plugin selects the core in this order:

1. `ADLC_NEXT_BIN`.
2. The pin.
3. `adlc-next` on the server's PATH. The plugin uses it when the pin is missing, is invalid, or does not point to a
   regular file.

Doctor cannot inspect the PATH of the running server. On macOS, the default desktop PATH can miss the running binary.
Then doctor prints:

`opencode-path: pinned; the default macOS desktop PATH (/usr/bin:/bin:/usr/sbin:/sbin) would not find this adlc-next`

Other desktop launches can also have a shorter PATH. The pin covers them too. This line does not fail doctor. It does
not change the separate check of the PATH that doctor inherited.

**Report skill.** When enabled, doctor installs the `adlc-next-report-issue` skill next to the plugin. It prints a
`skill:` line. In that state it prints `OK` only when the plugin and both skills are current.

When the integration is disabled, doctor respects that state and does not reinstall the plugin or skills.

**Shell completion.** Doctor installs the completion script (see Shell completion below) for the shell that `SHELL`
names. It prints one `completion:` line before the signing-key limit note. The line does not fail doctor.

| Line | When |
|---|---|
| `completion: ok (<path>)` | The file holds this binary's script. |
| `completion: installed (<path>)` | Doctor wrote the file: it was missing or held another version's script. |
| `completion: missing (<why>). Fix: <fix>` | `SHELL` is unset or names another shell, `HOME` is unset, the write failed, or zsh has no folder of the person's on `fpath`. |

| Shell | File |
|---|---|
| fish | `$XDG_CONFIG_HOME/fish/completions/adlc-next.fish`, else `~/.config/fish/completions/adlc-next.fish` |
| bash | `$BASH_COMPLETION_USER_DIR/completions/adlc-next`, else `$XDG_DATA_HOME/bash-completion/completions/adlc-next`, else `~/.local/share/bash-completion/completions/adlc-next` |
| zsh | `_adlc-next` in the first folder under `HOME` on the `fpath` of the person's interactive zsh |

- Doctor writes only this file. It never edits a shell startup file.
- For zsh, doctor reads `fpath` from `zsh -i -c`, with a limit of 3 seconds. When no folder under `HOME` is on
  `fpath`, doctor writes `~/.zfunc/_adlc-next` and the `missing` line names the one line to add to `~/.zshrc`.

#### Shell completion

`adlc-next completion zsh|bash|fish` prints a completion script for that shell. Another shell, a missing shell or an
extra argument is a usage error. `--session` and `--run` are usage errors.

The script holds no candidates. On Tab, it runs `adlc-next __complete <words…>`. The words are the words after
`adlc-next`, up to and including the word under the cursor. The binary prints one candidate per line.

- **The verb table.** One table in [`verbs.rs`](../crates/adlc-core/src/verbs.rs) lists every verb, its flags and
  its arguments. `--help` and completion read it. A test fails when the parser and the table disagree.
- **Static candidates.** The verbs, the options before the verb, each verb's flags and fixed values.
- **Dynamic candidates.** These come from the run state in the shared git folder, the settings and the dashboard rows:

  | Where | Candidates |
  |---|---|
  | `--run` | The runs in this repository, newest first |
  | `done --step`, `approve --waive` | The steps of this branch's run |
  | `answer` | The open question ids of this branch's run, then the options of that question |
  | `why` | The signals, the steps of this branch's run and `reviewer.<id>` |
  | `settings set` | The setting keys, then the key's fixed values |
  | `conformance` | The areas |
  | `dashboard --open` | The dashboard row numbers |
  | `completion` | `zsh`, `bash` and `fish` |

`__complete` is hidden from `--help`. It reads no eval settings. It never writes or locks a file and never calls the
network or a model. When its answer is not ready within 50 ms, it prints nothing. It always exits zero.

#### Disable, enable or uninstall

These commands take no arguments, `--session` or `--run`, except `enable --project` and
`enable --only claude-code|opencode`. Extra arguments are a usage error, and so is `--only opencode` with
`--project`.

`adlc-next disable` removes the OpenCode `adlc-next` plugin files and the `adlc-next-report-issue` and
`adlc-next-user-config` skills. It records the disabled state in `adlc-next.disabled` in the OpenCode config folder and
preserves personal settings and run data. It leaves unrelated files alone. Disabling is not `stop`: it does not stop an
existing run.

`adlc-next enable` reinstalls the plugin and both skills and enables the integration. While disabled, neither doctor
nor update reinstalls them.

`adlc-next uninstall` removes the integration and disabled marker, without removing unrelated files, personal settings
or run data. On a terminal it asks whether to remove the binary: `y` or `yes` opts in, and the default is no. Without a
terminal it keeps the binary.
For a package-managed binary, it uses the package manager when safe, or gives removal instructions instead.

These commands also handle the [Claude Code adapter](#the-claude-code-adapter). The Claude Code folder is
`CLAUDE_CONFIG_DIR`, or `.claude` in the home folder. The adapter files are `adlc-next/hook.mjs` and
`commands/adlc-next.md` in that folder.

| Command | Claude Code adapter |
|---|---|
| `enable` | Writes the adapter files. Merges the adapter's hooks into the user's `settings.json`, and its MCP server into the user's Claude Code config file. Skips Claude Code when its folder does not exist. |
| `enable --project` | Also merges the hooks into `.claude/settings.json` of the current repository, and the MCP server into `.mcp.json` at its root. Creates the folder for the adapter files when needed. |
| `enable --only claude-code` | Does the Claude Code part only, and creates the Claude Code folder when it does not exist. Reads no OpenCode folder, and leaves the OpenCode plugin, its skills and the disabled marker as they are. Prints `opencode: skipped (--only claude-code)`. |
| `enable --only opencode` | Does the OpenCode part only, and leaves the Claude Code files as they are. Prints `claude-code: skipped (--only opencode)`. |
| `disable`, `uninstall` | Removes the adapter's hook entries from the user's `settings.json`, and from `.claude/settings.json` and `.claude/settings.local.json` of the current repository. Removes the adapter's MCP server from the user's config file and from `.mcp.json` of the current repository. Then removes the adapter files. |

A hook entry is the adapter's when its command is exactly a command of
[settings.json](../adapters/claude-code/settings.json). With `CLAUDE_CONFIG_DIR`, the command names that folder in
place of `$HOME/.claude`. The rules for a settings file:

- Every other key, hook group and hook entry stays.
- Enable adds an adapter hook group only when no group that matches every call, or that has the adapter group's own
  matcher, already runs its command. A second
  enable changes nothing.
- Removal also removes a group, an event list or `hooks` that becomes empty because of it.
- A file that is not valid JSON, or whose `hooks` has a shape that cannot merge, is refused and stays as it is.
- A change writes a new file and renames it over the old one, with the old permissions. A symlinked user file
  stays a link, and its target changes. A symlinked repository file or `.claude` folder is refused.
- Before a change, the old text goes to `<file>.adlc-next.bak` next to the file, with the same permissions.
- When the file changes while the command runs, the command refuses and the file keeps the newer text.

The user's Claude Code config file is `.claude.json` in `CLAUDE_CONFIG_DIR`, or in the home folder. The adapter's
MCP server is the `adlc-next` entry of [mcp.json](../adapters/claude-code/mcp.json). The rules for the config file:

- The entry runs `adlc-next mcp` with `ADLC_NEXT_HARNESS=claude-code` in its `env`.
- Enable adds the entry under `mcpServers` only when no server has the name `adlc-next`. A server of that name that
  differs is the user's, and stays.
- Removal removes the entry only when it is exactly the adapter's entry. It also removes `mcpServers` when that
  becomes empty.
- The other rules for a user settings file apply: refusals, the atomic write, the followed symlink, the backup and
  the check for a newer change.
- The same rules apply to `.mcp.json` at the repository root, with the rules for a repository file: a symlinked
  `.mcp.json` is refused. Claude Code loads this file in every session of the repository, cloud sessions included.

Restart Claude Code after a change to its hooks. The command says so when one changed.

Restart OpenCode after disabling, enabling or uninstalling. Existing sessions may continue with the loaded integration
until the restart. These commands refuse when OpenCode reads a different config folder from doctor's install folder.
Align the folders and retry. These commands and doctor refuse symlinks in the integration folders or managed files. Move
the link and retry.

#### Update the core: `adlc-next update`

`adlc-next update` replaces the running binary with a release or with a build of a branch. It works on macOS and
Linux. It reads releases and commits through `gh`, so it needs the GitHub sign-in that doctor checks.

| Command | What it installs | Asks first |
|---|---|---|
| `adlc-next update` on a terminal | A release that the person picks from the three newest, or a branch typed in the picker | Picker |
| `adlc-next update` on a terminal with `TERM=dumb` | The newest release | Yes or no |
| `adlc-next update v<version>` on a terminal | That release | Yes or no |
| `adlc-next update <branch>` on a terminal | A build of the branch's commit | Yes or no |

- Update needs a person at a terminal: stdin and stdout must both be terminals. Without one, every form refuses,
  exits one and installs nothing. The next action names the `update-core` page and the owner's terminal.
- Update refuses when the program was started under a name other than `adlc-next`, such as a link. The shell guard
  reads that name.
- The question for a release is `Install adlc-next <tag> into <path>? [y/N]`, with the yes-or-no rules of a branch
  build. The installed release asks its own question instead (below).
- An argument that starts with `v` and a digit is a release tag. Any other argument names a branch.
- "Newest" counts pre-releases. Drafts do not count.
- Two arguments, an empty argument, `--session` or `--run` are usage errors. They exit two. The owner's
  `update --remote` form is the exception (§7.1, "Act on a run from another machine").

**Releases.**

- The picker starts with `Pick a release:`. Each release row shows the tag, `stable` or `pre-release`, the publish
  date and an `(installed)` mark. Up and down move. Enter installs. Escape, or `q` on a release row, cancels, and
  nothing changes.
- Below the releases, the `Build from a branch:` field takes a branch name. Down from the last release, or typing a
  branch character on a release row, moves to it. Enter with a valid name continues as `adlc-next update <branch>`,
  with its question. Enter with an empty or invalid name shows a hint and stays.
- Update prefers the archive `adlc-next-<version>-<target>.tar.gz`, and accepts the raw `adlc-next-<version>-<target>`
  when a release has no archive. The archive must hold exactly one regular file, `adlc-next`.
- A `SHA256SUMS` file of the release must list the download, and the download must match it.
- The new binary must report `adlc-next <version>` before it replaces anything.
- Every yes-or-no question reads the answer from the controlling terminal, `/dev/tty`, not from stdin. Without a
  controlling terminal, the answer is no.
- When the chosen release has the installed version and the installed binary has no build info, update asks
  `adlc-next <version> is already installed. Install it again? [y/N]`, with the yes-or-no rules of a branch build.
  A build without build info, such as a local `cargo build`, looks like the release of its version, so a person can
  replace it with the release.
- A person on a terminal may pick a release older than the installed one.

**Branches.**

- Update reads the branch's commit, then asks:
  `Install adlc-next from branch <branch> at <short commit> (<time>)? This builds code that may not be reviewed. [y/N]`
- `y`, `yes`, `n` and `no` count in any case. Enter and end of input mean no. Other input asks again.
- On yes, `cargo install --locked --git <repository> --rev <commit> adlc-core` builds exactly that commit. A push
  after the answer changes nothing.
- Without a terminal, update refuses and builds nothing.

The agent's shell guard denies every form of `adlc-next update` except its help (§8). The owner can also install a
release or a main-branch build from chat, on the core's confirmation page (`confirm` kind `update-core`, §7.2). From
another machine, the owner can sign the install of a release for the machine that holds a run, with
`adlc-next update --remote` (§7.1, "Act on a run from another machine").

**One install at a time.** An install holds an exclusive lock, `.adlc-next.update.lock`, beside the installed binary.
It holds the lock from the download or build to the end of doctor. A second install of the same binary refuses while
the lock is held, and changes nothing.

**Replacement.** Update writes the new binary to a new file with an unpredictable name beside the installed one, and
renames it into place. The new file must not exist before, so a link there refuses. The rename is atomic, and
doctor's pin stays valid when the integration is enabled. Then update runs the new binary's `doctor`. A
disabled integration stays disabled. When doctor fails, update exits one and says that the new binary is installed.

**Restart.** A successful install says that every OpenCode instance that uses this binary must restart to load the
new core and plugin.

- Until an instance restarts, it keeps the old core and plugin in memory, while new commands run the new binary.
  The two versions can disagree about run state and rules.
- Nothing restarts on its own. A restart of one child session does not reload the plugin or other instances.

**Refusals.** Each refusal exits one, keeps the installed binary and names the next action.

| Situation | Next action |
|---|---|
| The binary is in an npm platform package, `@mentimeter/adlc-next-<platform>/bin/` | The `npm install -g` command, or for a branch, how to leave npm |
| `gh` is missing, signed out or fails | Install `gh` or run `gh auth login` |
| The release or the branch does not exist | Check the name |
| No download for this computer | Pick another release, or build from source |
| A checksum is missing or does not match | Retry or pick another release |
| `cargo` is missing or the build fails | Install Rust with `rustup`, or fix the branch |
| The installed folder is not writable | Make it writable, or install in a folder you own |
| Windows | Build from source |

**Version line.** A build without a build commit prints `adlc-next <version>`. A branch build prints:

`adlc-next <version> (<branch> <short commit>, <YYYY-MM-DD HH:MM> <zone>)`

- A build that knows only its commit, from `ADLC_BUILD_COMMIT`, prints `adlc-next <version> (<short commit>)`. It adds
  the branch and the time when the build knows them.
- A build value that is not valid counts as unknown. A commit that is not 40 hex digits is never printed.

- The build stores the commit time. `--version` shows it in the local time zone of the person who runs it.
- The zone label is the zone's name when it has letters, such as `CET`. Otherwise it is the offset, such as `GMT+1`.
  When the time zone cannot be read, the time is in UTC and says `UTC`.
- On a terminal, the short commit links to the commit page. When stdout is not a terminal, the commit URL follows on
  the same line.

#### A core older than the repository

A repository can use a config key that a newer adlc-next added. An older core does not know the key, so it reads
the key as an error. `doctor` and `start` then say that the core is older than the repository, or may be older, and
they name the update routes.

The core compares itself with the checkout at the repository root:

| Core and checkout | Order |
|---|---|
| The core's build commit is `HEAD`, or `HEAD` is an ancestor of it | Not older |
| The core's build commit is a strict ancestor of `HEAD` | Older |
| No build commit decides, and the checkout is the adlc-next source tree, with a higher workspace version | Older |
| No build commit decides, and the checkout is the adlc-next source tree, with a lower workspace version | Not older |
| Anything else | Unknown |

- Only a branch build has a build commit (§7.1, "Update the core"). A release build, and a build of
  `cargo install --git` without `adlc-next update`, has none.
- A build commit that the checkout does not hold, as in a shallow clone, decides nothing.
- The checkout is the adlc-next source tree when `crates/adlc-core/Cargo.toml` names the package `adlc-core`. The
  version is `version` under `[workspace.package]` in the root `Cargo.toml`, in semantic-version order.

A `config` refusal whose message names an unknown key changes by the order:

| Order | Message | Next action |
|---|---|---|
| Older | "This core is older than the repository: <core>, <why>. The config uses unknown key <key>, which a newer core knows." | "Do not remove the key." and the update routes |
| Unknown | The original message, then "This core may be older than the repository: <core> does not know <key>, and a newer adlc-next may. If so, do not remove the key." | The original next action, then the update routes |
| Not older | Unchanged | Unchanged: the key is a typo |

- `<core>` is `adlc-next <version> (build commit <short commit>)`, or `adlc-next <version> (no build commit)`.
- The code stays `config`.
- Under Claude Code, the update routes name only routes that exist there: the owner's terminal in a local session,
  `adlc-next update --remote` for a release build in a run, and otherwise a new session in an environment that
  builds from main. They add that a cloud environment can reuse a container, so a changed setup script forces a fresh
  build. Under another harness, they name the owner's terminal, the `confirm` kind `update-core` and
  `updateElsewhere`.
- Doctor's `human-gates` line carries the changed message. When the order is older, doctor also prints
  `core: older than the repository: <core>, <why>. Fix: <routes>` after the `human-gates` lines.
- `start` reads the run base's gate policy. When it names a key that this core does not know, and the order is not
  "not older", `start` adds the message and the next action to its reply's `notice`. The run still starts.
- Only an order of older says that the core is older. An unknown order keeps the original message, because the key
  can be a typo.
- The harness only picks the route text. Nothing here installs a core or widens what the agent may run.

#### Report a problem: `adlc-next report`

`adlc-next report [--run ID]` shows the run of this branch, or the named run. It shows:

- the id, branch, step, status, title and last refusal;
- who the run waits for;
- up to five log events;
- the OS, and the core and harness versions.

It scrubs the whole bundle like evidence. It writes nothing.

- With no run, it prints `run: none` and exits 0.
- An unknown or invalid run id exits 1.

#### Review eval: `adlc-next review-eval`

`adlc-next review-eval --base REV [--head REV] [--trials N] [--max-cost USD] [--json]` shows whether a change to team
rules weakens review. `--head` defaults to `HEAD` and `--trials` to 3 (1 to 10). `--max-cost` defaults to
`review.evalMaxCost` in the base config, and to 2.00 US dollars without it. The rules are in §11.2, "Review eval".

- It prints a Markdown report, or with `--json` one `adlc.review-eval/1` object.
- It exits 0 for `skip`, `pass` and `warn`, and 1 for `block`, `needs-owner`, `partial` or an error. A usage error
  exits 2.

#### Recurring findings: `adlc-next learn report`

`adlc-next learn report [--days N] [--runs N]` counts recurring finding fingerprints (§9.2) in merged, certified runs.
It prints one JSON object. It writes nothing, calls no model and opens no pull request.

The report reads the local `refs/adlc/cert/*` chains. A run counts when all of these are true:

- Its chain passes the chain check without a signer identity check. Use `verify --chain` for identities (§7.3).
- The last statement is a passing real `certificate`, not an eval statement, for the ticket of the ref.
- The run merged: the default branch (§9.3) holds `.adlc/changes/<ticket id>/ticket.json`, or the certified commit is
  an ancestor of the default branch.

The window is the newest `--runs` runs (default 50) whose certificate `time` is within `--days` days (default 60).

| Rule | Value |
|---|---|
| Cluster key | The exact fingerprint `id` |
| A run's ticket | The `request.source.ref` of the merged ticket when its kind is `issue`. Otherwise the ticket id |
| Recurrence | A run with a `confirmed` or `survived` entry for the `id` |
| Shown cluster | 3 or more recurring runs across 2 or more tickets. 2 runs when a `confirmed` entry is high or critical |
| Refutations | `refutedRuns` counts runs with a `refuted` entry for the `id`. They never make a cluster |
| Narrowing candidate | A `kind` and `category` with `refuted` entries in 3 or more runs, in `noisy` |

The reply has these fields:

- `ok`: `true`.
- `window`: `days`, `runs` and `base`, the default branch commit.
- `runs`: counts of `scanned`, `withFingerprints`, `noFindings`, `withoutFingerprints`, `badEvidence` and
  `notMergedOrNotCertified`.
- `clusters`: one object for each shown cluster with `id`, `kind`, `category`, `bucket`, `check`, `severity`, `runs`,
  `tickets`, `refutedRuns`, `threshold`, `refs` and `learning`. Each ref is `{ticket, certificate}`. Most runs first,
  then by `id`.
- `learning`: the id of the learning that covers the cluster, or `null`. See "Clusters without a learning" below.
- `unlearned`: the number of shown clusters whose `learning` is `null`.
- `belowThreshold`: the number of other clusters with a recurring run.
- `noisy`: one `{kind, category, refutedRuns}` for each narrowing candidate.

A certificate without a `findings` entry counts in `withoutFingerprints` when a `review` or `second-opinion`
statement of its chain has a confirmed or dismissed finding. Otherwise it counts in `noFindings`. The report never
reads raw review evidence to fill in a missing entry. A `findings` entry that is missing locally, repeated, or not
valid counts in `badEvidence`. These runs add no cluster.

- The report shows structured fields and references only, never finding text. It scrubs its output like evidence.
- No default branch refuses `learn-no-base` and exits 1. A ledger line that breaks the schema refuses `learn-ledger`
  and exits 1. A bad flag exits 2.
- Fetch the certificate and evidence refs first, for example
  `git fetch origin '+refs/adlc/*:refs/adlc/*'`.

##### Clusters without a learning

The ledger (see "The ledger" below) of the default branch commit says which shown clusters have a learning:

| Learning in the ledger | Clusters it covers |
|---|---|
| `review-rule` | The cluster whose `id` is the learning's `fingerprint` |
| `lint-rule` | The cluster whose `id` is the learning's `fingerprint`. Its check is part of the id |
| `agents-note` | Every `review` cluster of the learning's `category`, in any bucket |
| `skill` | The `mutation-survivor` cluster whose `id` is the learning's `fingerprint` |

No ledger means no learning. A retired learning (see "Retire learnings" below) covers no cluster. A
`mutation-survivor` cluster can only have a skill.

**Certificate notice.** When a real run writes its certificate, the core counts the shown clusters without a learning,
with the default window of `learn report`. When the count is 1 or more, the `done` reply's `notice` says
`<N> recurring finding cluster(s) have no learning` and names `learn report` and `learn propose`. The notice never
blocks. When the core cannot make the count, it shows no notice. Eval runs show none.

**Opt-in gate.** The run base config may turn on a red gate: `{"learn":{"gate":"high"}}` in `.adlc/config.json`.

| `learn.gate` | Effect at the closing step |
|---|---|
| Absent or `off` | The notice only. This is the default |
| `high` | Before the certificate, `done` refuses `learn-gate` for the owner while a shown cluster without a learning is a `review` cluster that is high or critical, or that the `security` reviewer found. The message lists the cluster ids |

- The gate fails closed. With `high`, a count that cannot be made also refuses `learn-gate`, and the message names the
  refusal code of the count, such as `learn-no-base` or `learn-ledger`.
- The `learn` keys are `gate` and `retire` (see "Retire learnings" below). Any other key, any other `gate` value and
  a bad `retire` value refuse `config`. So a typing error never turns the gate off.
- The core reads `learn.gate` from the root `.adlc/config.json` of the run base only. A `.adlc/config.json` in a
  folder below the root that holds a `learn` section refuses `config` at the closing step, with the gate on or off.
- The core reads the ledger from the committed tree of the default branch commit, never from the run branch or the
  working tree. So a learning that merges during the run lets `done` pass, and a ledger line on the run branch does not.
- The notice and the gate message hold counts, cluster ids and commands only. They never hold finding text.
- To finish a run without a learning, the owner turns `learn.gate` off on the default branch and starts a new run.
- The [learned vectors](../conformance/vectors/learn/learned.jsonl) pin which clusters have a learning, which the gate
  holds, and the values of `learn.gate`.

#### Propose learnings: `adlc-next learn propose`

`adlc-next learn propose [--days N] [--runs N] [--open-pr] [--statement FILE]` turns recurring, confirmed review
findings and recurring mutation survivors into a proposal: a pull request that a person reviews and merges. It never
applies a learning, and it never merges. For review findings, it chooses the most mechanical form that fits: a lint
rule when the cluster has a learnable check (§9.2), else a review rule or an agents note. A cluster of mutation
survivors becomes an agent skill.

- Without `--open-pr`, it is a dry run. It prints one JSON object and writes nothing, locally or on the host.
- With `--open-pr`, it writes only through the host API. The local checkout and refs do not change.
- It calls no model. A weekly CI job of the client repository calls it, outside any run, so an agent cannot write
  its own rules.

It reads the same window and the same merged, certified runs as `learn report`. It reads `REVIEW.md`, `AGENTS.md` and
the ledger from the default branch commit, never from the working tree.

| Rule | Value |
|---|---|
| Counted run | Its merged pull request has an approving latest review from 2 or more distinct people, other than the author. A person who approved twice counts once. Bots do not count |
| Counted fingerprint | A `review` fingerprint with outcome `confirmed`, or a `mutation-survivor` fingerprint with outcome `survived`. Refutations never count |
| Rule | A fingerprint `id` in 3 or more counted runs across 2 or more tickets. 2 runs when a finding is high or critical |
| Lint rule | A rule whose fingerprint `check` is learnable (§9.2). Every other rule is a review rule |
| Agents note | A `category` with the same thresholds, in 3 or more buckets |
| Skill | A `mutation-survivor` fingerprint `id` in 3 or more counted runs across 2 or more tickets. A survivor has no severity, so 2 runs are never enough |
| Learnings in one pull request | At most 3. Lint rules first, then review rules, then notes, then skills. Most runs first, then by fingerprint |
| Open learn pull requests | At most 1. Its head branch starts with `adlc-learn/`, or it has the label `adlc-learn` |

The host finds a run's pull request from the commit that its certificate certified. Only a run with a confirmed review
fingerprint or a survived mutation fingerprint asks the host. Such a run without 2 approvers counts in
`runs.notApproved`.

##### The forms

| Form | Target | What it adds |
|---|---|---|
| `lint-rule` | `<bucket>/REVIEW.md`, or `REVIEW.md` for the bucket `.` | One section, `## Learned lint rule` with the learning id and one `adlc-lint` block, at the end of the file. No probes |
| `review-rule` | `<bucket>/REVIEW.md`, or `REVIEW.md` for the bucket `.` | One section, `## Learned rule` with the learning id, at the end of the file. Probes in `.adlc/review-evals/probes/<id>/` |
| `agents-note` | `AGENTS.md` at the root | One line in the learned section at the end of the file. Without the file, the note is skipped with `no-agents-file` |
| `skill` | `.claude/skills/<id>/SKILL.md` at the root | A new file. When a file is at that path, the skill is skipped with `skill-exists` |

- The learning id is `learn-` and the 16 hex digits of the fingerprint id. A note's fingerprint uses the bucket `*`.
- The rule names its scope, its source counts, one fixed check sentence for the category and its probes.
- The probes are `probe.json`, `trips.diff` and `clean.diff`. Each diff adds one synthetic file in the bucket.
  `trips.diff` breaks the rule; `clean.diff` does not. The file is language-neutral pseudo-code, so the core holds no
  language-specific code.
- The learned section starts with `<!-- adlc-learn:start -->` and ends with `<!-- adlc-learn:end -->`. It holds at most
  40 lines, markers included. A full section skips the note with `agents-section-full`.

A lint rule is a team lint rule (§11.3) of its folder:

- The block holds one `adlc.lint/1` document with one rule. The rule id is the learning id, so the rule runs as
  `team-learn-<16 hex digits>`.
- The core copies the matcher, message and fix of the learnable rule from the built-in pack data. It never copies
  finding text.
- The severity is `error`, so the rule refuses static checks. Without its own `files`, the rule gets the file globs of
  its pack. A structural rule without its own `grammars` gets the grammars of its pack.
- The block must load as a team lint block of the target, with every built-in grammar. Otherwise the learning is
  skipped with `lint-load`.
- The block holds no ignore. A team rule only adds findings, and its id has the `team-` prefix, so a lint rule can
  never replace, shadow or turn off a pack rule or a floor rule (§11.2).
- The prose names the scope, the source counts and the check. It says plainly that merging the section makes the
  rule blocking. It passes the prose profile below.

A skill is an agent skill that both Claude Code and OpenCode load from the repository:

- Both harnesses read project skills from `.claude/skills/<name>/SKILL.md`. OpenCode reads that path as a
  Claude-compatible location. So one file serves both, and no adapter installs it.
- The file is at the root, not in the scope folder. Claude Code loads a skill in a folder below the start folder only
  after it reads a file there, so a root skill is listed from the start.
- The frontmatter holds only `name` and `description`, the fields that both harnesses read. `name` is the learning id,
  which is also the folder name. The id is lowercase letters, digits and hyphens, and at most 64 characters, as both
  harnesses require.
- The description says when to use the skill: a change in the scope folder. The body names the scope, the mutation
  rule and the source counts, then three fixed steps: find each changed line where the mutation applies, write a test
  that fails when the mutation is made, and run the folder's tests.
- The text comes from a fixed template and the mutation rule id, the bucket, the id and counts only. It never holds
  finding text, a mutant's code or a command. It passes the prose profile below.
- The proposal only creates the file. A person owns a file that is already at the path.
- A skill is agent instruction. Its file is under the built-in trust root `.claude/**` (§5, "Exact rules for the
  initial signals"). So a run that adds, changes or deletes a skill raises `trust-root-change`, and so does a change
  under `.opencode/**`.

##### The ledger

`.adlc/learnings/ledger.jsonl` holds one JSON line for each proposed learning, with the schema `adlc.learning/1`:

| Field | Value |
|---|---|
| `id`, `fingerprint` | The learning id and its fingerprint id |
| `check` | The fingerprint check, when it has one. Required for a lint rule; never on a note or a skill |
| `form`, `category`, `scope`, `target` | The form, the reviewer id (the mutation rule id for a skill), the bucket (`*` for a note) and the target file |
| `probes` | The probe folder of a review rule. `null` for a lint rule, a note and a skill |
| `evidence` | Up to 50 `{ticket, certificate}` references. Never a quote |
| `baseline` | `recurringRuns` and `windowRuns`: the recurrence before the learning |
| `window` | `days`, `runs` and `base` |
| `inputDigest` | The SHA-256 of the base, the window and the sorted certificates of the counted runs |

- A line has no other field. Each field must match the others: the id, the fingerprint with its check, the target and
  the probes. A line without a check has no `check` key. The fingerprint of a skill has the kind `mutation-survivor`;
  every other form has the kind `review`.
- A fingerprint already in the ledger, or an id already in the target file, is never proposed again. A retired
  fingerprint is skipped with `retired`, and any other one with `already-learned`.
- The ledger also holds `retired` lines (see "Retire learnings" below). A retired learning is not active: `learn
  report`, the gate, the notice and `stats` read only active learnings.
- A ledger line that breaks the schema refuses `learn-ledger` and exits 1.

##### The sanitizer

Finding text is untrusted. The proposal never reads it: fingerprints hold none, and the review state is not read. Each
text is built from fixed templates and these fields only: the category, the bucket, counts, ids and references.

- A category is a lowercase id of at most 40 bytes: letters, digits and inner hyphens.
- A bucket is `.` or folder names joined by `/`, at most 120 bytes. A name holds letters, digits, `.`, `_` and `-`,
  and does not start with `.` or `-`. A rule's bucket must be a folder of the base commit.
- A check is `<pack>/<rule>`: two ids with the rules of a category.
- A field that breaks its schema skips the learning with `field`.

Each finished text must then pass every check of its profile, or the learning is skipped with the check's reason:

| Check | Prose | Probe diff | Lint block |
|---|---|---|---|
| `length`: a rule at most 12 lines and 1200 bytes, a note 300 bytes, a skill 20 lines and 1500 bytes, a diff 2 KB, a lint block 8 KB | Yes | Yes | Yes |
| `control`: no control character other than a line break | Yes | Yes | Yes |
| `url`: no URL scheme or web address | Yes | Yes | Yes |
| `agent-instruction`: no text that steers an agent, such as "ignore previous" or a system prompt | Yes | Yes | Yes |
| `secret`: the evidence scrubber does not change the text | Yes | Yes | Yes |
| `markup`: no `<` or `>`, other than the section markers | Yes | No | No |
| `command`: no command word or operator, no code fence, and code spans hold only an id or a path | Yes | No | No |

- The sanitizer never repairs a text. It rejects the learning.
- Each touched file keeps every line of the base, in order. A proposal that would change or remove a line refuses
  `learn-not-additive`. Retiring a learning is a separate pull request (see "Retire learnings" below).

##### The pull request

- Title: `chore(learn): propose <N> learning(s) from review evidence`. With skills only, the end is `from mutation
  evidence`; with skills and other forms, it is `from review and mutation evidence`.
- Branch: `adlc-learn/<base>-<digest>`, with the first 12 hex digits of the base commit and the first 8 of the input
  digest. The base in the name shows a stale proposal. Base: the default branch.
- Label: `adlc-learn`.
- Body: a table of the learnings, the evidence references of each, the window, the base and the input digest, and a
  review checklist. The body passes the prose checks, or the proposal refuses `learn-sanitize`.
- The token comes from `GH_TOKEN`, `GITHUB_TOKEN` or `gh auth token`. A dry run needs read access to pull requests.
  `--open-pr` also needs write access to contents, pull requests and issues (for the label).

The reply has these fields:

- `ok`, `dryRun`, `window` and `inputDigest`.
- `runs`: the counts of `learn report`, and `notApproved`.
- `learnings`: one object for each learning with `id`, `form`, `fingerprint`, `check`, `category`, `scope`, `target`,
  `probes`, `runs` and `tickets`. `check` is `null` without one.
- `skipped`: one `{fingerprint, form, category, scope, reason}` for each candidate that was not proposed.
- `files`: one `{path, mode, added}` for each touched file. `mode` is `create` or `add`.
- `pullRequest`: `{title, body, branch, base}`, or `null` without learnings.
- `opened`: `{number, url}` after `--open-pr`, else `null`.
- `statement` and `statementDigest`: the learn statement (below) and the SHA-256 of its stored bytes.

Refusals: an open learn pull request refuses `learn-pr-open`. No host access refuses `learn-host`. No default branch
refuses `learn-no-base`. A `--statement` file that cannot be written refuses `learn-statement`. Each exits 1. A bad
flag exits 2. The [propose vectors](../conformance/vectors/learn/propose.jsonl) pin the field schema, the sanitizer,
the candidates, the lint rules and the approver count.

##### The learn statement

The learn statement records what one proposal read. It follows the in-toto statement format (§9.2).

| Field | Value |
|---|---|
| `subject` | One entry: `{name: "learn-input", digest: {sha256: <the hex digits of inputDigest>}}` |
| `predicateType` | `<repository URL>/learn-run/v1` |
| `predicate.base` | The default branch commit |
| `predicate.window` | `days` and `runs` |
| `predicate.ledger` | The SHA-256 of the ledger text of the base commit, or `null` when the base has no ledger |
| `predicate.evidence` | The SHA-256 of the sorted certificate commits of every run of the window, as a JSON array |
| `predicate.windowRuns`, `predicate.countedRuns` | The runs of the window, and the runs that 2 or more people approved |
| `predicate.inputDigest` | The input digest of the reply |
| `predicate.proposal` | `{branch, files}`: the branch and the SHA-256 of the JSON object of each file's new contents, with `null` for a deleted file. `null` without learnings |
| `predicate.tool` | `{version}` of adlc-next |

- The stored bytes are compact JSON and one newline. The statement holds digests, ids and counts, never finding text.
- `--statement FILE` writes the stored bytes to a new file. The file must not exist, and its folder must be outside
  the working tree. So the checkout still does not change.
- The file is written before the pull request opens. A failed open still leaves the record of what was read.
- The CI job keeps each statement with the workflow run and signs it with a GitHub artifact attestation (see "The
  learn job in CI" below). `adlc-next learn verify` checks that a statement binds a learn pull request (see "Verify a
  learn pull request" below).

##### The learn job in CI

`adlc-next init --learn-ci` writes `.github/workflows/adlc-learn.yml`. A present file is never changed: `init` prints
`learn-ci: kept`. Otherwise it prints `learn-ci: added` and asks the owner to commit the file.

The job runs once a week and when a person starts it. It runs in the repository's own CI, outside any run:

1. It installs the adlc-next release of the version that wrote the file, and checks it against the release's
   `SHA256SUMS`.
2. It fetches `refs/adlc/*` and the branch mirror (§9.1). The token is passed in one command's header and is not
   stored.
3. It runs `learn report`, then `learn propose --open-pr --statement <file>`, then
   `learn propose --retire --open-pr --statement <file>`. For each proposal, an open learn pull request
   (`learn-pr-open`) ends that step without an error. Any other refusal fails the job.
4. It checks each statement file against the `statementDigest` of its reply. It uploads the report, each reply and
   each statement as an artifact of the workflow run.
5. When the learn job succeeds and wrote a statement, a second job, `sign`, signs each statement file. It uses
   `actions/attest-build-provenance`, a keyless Sigstore signature with the workflow's OIDC identity. The attestation
   names the repository, the workflow file, the commit and the run. No key or secret is stored.

The `sign` job is the only job that holds the OIDC token. GitHub grants permissions to a job, not to a step, so the
token is kept in a job of its own. That job checks out no code, runs no script and runs no adlc-next code. It only
downloads the artifact and signs the statement files.

- A failed learn job leaves its statements unsigned. So a learn pull request from a failed job does not verify.
- Artifact attestations need a public repository, or GitHub Enterprise Cloud for a private or internal repository.
  Without them the `sign` job fails, and the learn pull requests of that run do not verify.

The owner of a repository without artifact attestations can opt out with `adlc-next init --learn-ci --unsigned`. The
workflow then has no `sign` job, and it holds this line, the unsigned mark, at the start of a line:

```text
# adlc-next: unsigned by choice. No learn pull request from this workflow verifies.
```

`learn verify` refuses `learn-unsigned` for a pull request whose base holds the mark (see "Verify a learn pull
request" below). Signing stays the default.

Only one learn pull request is open at a time. So in a week where `learn propose` opens a pull request, the retire
step finds it open and waits for a later week.

The safety check reads the workflow text. `init` writes a file that passes it, and doctor runs it:

| Code | Rule |
|---|---|
| `trigger` | The only triggers are `schedule` and `workflow_dispatch`. The text never names `pull_request_target` |
| `permissions` | Top-level `permissions: {}`. A job asks only for `contents`, `pull-requests` and `issues`, each `read` or `write`. Only a signing job asks for `id-token` or `attestations`, and it asks for exactly `id-token: write` and `attestations: write` |
| `unpinned` | Each `uses:` names `owner/repo@` and a full commit SHA |
| `run-interpolation` | No `${{` expression in a `run:` script. Values reach a script through `env:` |
| `token` | No secret other than `GITHUB_TOKEN` |
| `credentials` | Each `actions/checkout` sets `persist-credentials: false`. An auth header goes to one git command with `git -c`, never into the git config, and no credential helper is stored |
| `bounds` | Top-level `concurrency` with `cancel-in-progress: false`, and `timeout-minutes` on each job |
| `structure` | A job has no flow mapping or flow sequence (except `needs: [...]`), explicit key, anchor, alias, tag or merge key outside scripts. No job has a job-level `uses:`, `secrets:`, `container:` or `services:` |
| `signing` | A signing job has no `run:` step. Its only actions are `actions/download-artifact` and `actions/attest-build-provenance`. Its download sets no `run-id`, `repository` or `github-token` |
| `unsigned` | A signing job uses `actions/attest-build-provenance`, or the file holds the unsigned mark. Not both |

- The learn job asks for `contents: write`, `pull-requests: write` and `issues: write`, which `--open-pr` needs.
- The `sign` job asks for `id-token: write` and `attestations: write`, which the attestation needs.
- The repository setting that allows GitHub Actions to create pull requests must be on.
- The [CI vectors](../conformance/vectors/learn/ci.jsonl) pin the safety check.

#### Retire learnings: `adlc-next learn propose --retire`

`adlc-next learn propose --retire [--open-pr] [--statement FILE]` proposes to retire learnings that no longer earn
their keep. The proposal is one pull request that a person reviews and merges. It never applies a change, and it
never merges.

- Without `--open-pr`, it is a dry run. With `--open-pr`, it writes only through the host API. The checkout and refs
  do not change.
- It calls no model and asks the host nothing about approvals. It reads the ledger, the targets and the root
  `.adlc/config.json` from the default branch commit, never from the working tree.
- It takes no `--days` or `--runs`: the settings below set its window. A bad flag exits 2.

##### When a learning is retired

The proposal checks each active learning of the ledger in this order. The first reason that holds wins.

| Reason | When | What the pull request does |
|---|---|---|
| `floor` | The category is a security-floor reviewer: `security` or `contract` (§11.2, "Rule controls") | Nothing. The learning is skipped and never retired |
| `target-gone` | The target file is gone, or it holds no line with the learning id | Deletes the probe files that are left |
| `target-edited` | The learning's section or line no longer matches its template, appears twice, or is outside the learned section | Keeps the text, which a person now owns. It only adds the `retired` line |
| `rot` | The text matches its template, and every file that its folders held at the learning's `window.base` was deleted. Or the check of a lint rule is no longer learnable (§9.2) | Removes the section or line and deletes the probe files. Deletes a skill file |
| `decayed` | The newest `quietRuns` runs in a row that held the learning have no recurrence of it | Removes the section or line and deletes the probe files. Deletes a skill file |

- A skill is its whole file. It matches its template when every line matches, with any counts in the source line. The
  id elsewhere in the file is an edit. A file without the id is gone.
- A review rule, a lint rule and a skill name their scope folder. The root `.` never rots. A note names up to 3 folders. A
  note that names more folders than it shows never rots.
- A folder still holds code when it holds a file other than a `REVIEW.md`. When no folder of a learning holds code,
  the core compares the learning's `window.base` with the base, with rename detection over the whole tree. A file
  that was renamed or moved, a `window.base` that is not present locally, or a folder that held no file at that
  commit makes the learning `uncertain`. An uncertain learning is skipped, not retired.
- The template match ignores the counts of the source line. Any other change is an edit.
- A lint rule's section is its prose and one `adlc-lint` block. The block must hold one rule, with the learning id as
  its id and the severity `error`. The matcher is not compared, because it comes from the pack data of the version
  that wrote it. A lint rule whose check is no longer learnable is checked by its block only.
- A learned lint rule is never a floor rule (§11.2): its id is a learning id, and a floor rule is never learnable.
- A run held a learning when its certified commit's ledger holds it as active. A recurrence is the same as the rate
  after in `stats`: a `confirmed` or `survived` entry for the fingerprint of a rule or a skill, or a `confirmed`
  `review` entry of a note's category.
- The window is every merged, certified run (see `learn report`) within `days` days, up to 2000 runs. A learning
  with fewer held runs than `quietRuns` never decays. So a learning that no run held is kept: no data is not a quiet
  cluster.
- A rule file that holds nothing after the removal is deleted, and so is a skill file. `AGENTS.md` is never deleted,
  and its learned section keeps its markers.
- At most 3 learnings go in one pull request: `target-gone`, then `rot`, then `target-edited`, then `decayed`, then by
  id. The others are skipped with `over-limit`.

##### Settings

The root `.adlc/config.json` of the default branch may set `{"learn": {"retire": {"quietRuns": N, "days": D}}}`.

| Key | Default | Allowed |
|---|---|---|
| `quietRuns` | 50 | A whole number from 10 to 1000 |
| `days` | 90 | A whole number from 30 to 3650 |

- A missing key keeps its default. Any other key or value refuses `config` and exits 1, so a typing error never
  makes retirement faster.
- The closing step reads the same section for `learn.gate`, so a bad `retire` value refuses there too.

##### The `retired` line

The pull request appends one line to `.adlc/learnings/ledger.jsonl` for each retired learning, with the schema
`adlc.learning-retired/1`:

| Field | Value |
|---|---|
| `id`, `fingerprint` | The learning id and its fingerprint id |
| `reason` | `target-gone`, `rot`, `target-edited` or `decayed` |
| `heldRuns` | The runs of the window that held the learning |
| `quietRuns` | The newest of those runs in a row without a recurrence. At least 1 for `decayed`, and at most `heldRuns` |
| `window` | `days`, `runs` and `base` of the proposal |
| `inputDigest` | The input digest of the proposal |

- A line has no other field. It must name an earlier learning line with the same id and fingerprint, and a learning
  is retired once. Otherwise the ledger refuses `learn-ledger`.
- The ledger only grows. A retired learning is not proposed again by `learn propose`. To bring it back, a person adds
  it by hand.

##### Safety

- Each text comes from fixed templates and these fields only: ids, the category, the scope, the target, reason codes
  and counts. The body passes the prose checks of the sanitizer (see "The sanitizer" above), or the proposal refuses
  `learn-sanitize`.
- Each touched file other than the ledger only loses the learning's own lines, in order. It gains no line. The
  ledger only gains lines. Otherwise the proposal refuses `learn-not-subtractive`.
- The pull request deletes only the files of the learning's probe folder, an emptied rule file and a skill file.
- An edited text is never removed. A floor learning is never retired.

##### The pull request

- Title: `chore(learn): retire <N> learning(s) that no longer earn(s) their keep`.
- Branch: `adlc-learn/retire-<base>-<digest>`, with the first 12 hex digits of the base commit and the first 8 of the
  input digest. Base: the default branch. Label: `adlc-learn`.
- It is a learn pull request, so only one learn pull request of either kind is open at a time.
- Body: a table of the learnings with the reason, the held runs and the quiet runs; the meaning of each reason; the
  window, the settings, the base and the input digest; and a review checklist.
- The input digest is the SHA-256 of the mode `retire`, the base, the window, `quietRuns` and the sorted certificates
  of the window's runs.
- `--statement FILE` writes the learn statement as for `learn propose` (see "The learn statement" above).
  `predicate.countedRuns` is the number of runs of the window.

The reply has these fields:

- `ok`, `dryRun`, `mode` (`retire`), `window`, `settings` (`{quietRuns, days}`), `runs` (the counts of `learn
  report`) and `inputDigest`.
- `retirements`: one `{id, form, category, scope, target, reason, heldRuns, quietRuns}` for each learning.
- `skipped`: one `{id, form, category, scope, reason}` for each learning that was not retired. `reason` is `floor`,
  `uncertain`, `over-limit`, or why the target cannot be read, such as `target-not-file`.
- `kept`: the number of active learnings that still earn their keep.
- `files`: one `{path, mode, added, removed}` for each touched file. `mode` is `add` or `create` for the ledger,
  `remove` for a target that loses lines and `delete` for a deleted file.
- `pullRequest`, `opened`, `statement` and `statementDigest`, as for `learn propose`.

Refusals: an open learn pull request refuses `learn-pr-open`. No host access refuses `learn-host`. No default branch,
or a default branch that moves during the read, refuses `learn-no-base`. A bad setting refuses `config`. Each exits 1.
The [retire vectors](../conformance/vectors/learn/retire.jsonl) pin the settings, the decay, the `retired` line and the
template match.

#### Export learnings: `adlc-next learn export`

`adlc-next learn export` prints the merged learnings of the default branch as one portable JSON document. It takes no
flag. It writes nothing, asks the host nothing and calls no model.

- It reads the ledger and the target files from the default branch commit, never from the working tree.
- It exports each active learning (see "The ledger" above) that its target file still holds. A target holds a
  learning when the learning's section or line is there, as `learn propose --retire` finds it.
- An active learning that its target does not hold counts in `notHeld`. A target that is not a regular file holds
  none.

The reply is `{ok, export}`. `export` has the schema `adlc.learn-export/1`:

| Field | Value |
|---|---|
| `schema` | `adlc.learn-export/1` |
| `base` | The default branch commit |
| `tool` | `{version}` of adlc-next |
| `learnings` | One object for each exported learning, by id |
| `counts` | `byForm`, `byCategory` and `byPack`: the exported learnings counted by form, by category, and by the pack of their check. A learning without a check counts in no pack |
| `retired` | The learnings of the ledger that a `retired` line retires |
| `notHeld` | The active learnings that their target does not hold |

Each learning has exactly these fields:

| Field | Value |
|---|---|
| `id`, `fingerprint`, `form`, `category`, `scope`, `target` | As in the ledger line |
| `check` | As in the ledger line, or `null` without one. The key is always present |
| `text` | `template` when the section or line matches its template, `edited` when a person changed it |
| `baseline` | `recurringRuns` and `windowRuns`, as in the ledger line |

- The export holds ids, the fields above and counts only. It never holds finding text, prose of a target file,
  evidence references, ticket ids, certificate commits, input digests or the repository URL.
- Each field follows the rules of the ledger line and of the sanitizer (see "The sanitizer" above). A learning id
  appears once.
- The core checks the finished document against the schema before it prints it. The reply is scrubbed like the other
  `learn` replies.
- No default branch refuses `learn-no-base`. A ledger line that breaks the schema refuses `learn-ledger`. A document
  that breaks the schema refuses `learn-export`. Each exits 1. Any argument after `export` exits 2.
- The [export vectors](../conformance/vectors/learn/export.jsonl) pin which learnings are exported, the counts and the
  schema check.

#### Verify a learn pull request: `adlc-next learn verify`

`adlc-next learn verify --statement FILE --head REV` checks that a learn statement binds a learn pull request. `FILE`
is a statement from the artifact of the learn job's run. `REV` is the head commit of the pull request. The check is
read-only. It reads the statement file and the git objects of this repository, and asks no host and no model.

A reviewer checks a learn pull request in three steps:

1. Download the artifact `adlc-next-learn` of the run that opened the pull request.
2. Check the signature: `gh attestation verify FILE --repo OWNER/REPO --signer-workflow
   OWNER/REPO/.github/workflows/adlc-learn.yml --source-ref refs/heads/<default branch> --deny-self-hosted-runners`.
   This proves that the learn workflow of the default branch wrote the file on a GitHub-hosted runner. Without
   `--source-ref`, a workflow that someone edited on another branch would also pass.
3. Fetch the head, such as with `git fetch origin pull/<number>/head`, and run
   `adlc-next learn verify --statement FILE --head FETCH_HEAD`. Then compare `branch` in the reply with the branch of
   the pull request.

`learn verify` does not check the signature. Step 2 does. When the workflow file of the base holds the unsigned mark,
there is no signature to check. Then `learn verify` runs the checks below and still refuses `learn-unsigned` (exit 1):
the binding holds, but the pull request is not verified. A workflow file of the base that cannot be read refuses
`learn-verify`. Each check below must hold, or the command refuses
`learn-verify` and exits 1:

| Check | Rule |
|---|---|
| Stored form | The file is the stored bytes of a statement: compact JSON with sorted keys and one newline, at most 1 MiB |
| Shape | `_type`, `predicateType` and one subject `learn-input` whose digest is `predicate.inputDigest` |
| Proposal | `predicate.proposal` is not `null`, and its branch starts with `adlc-learn/` |
| Base | `REV` is a commit with exactly one parent, and that parent is `predicate.base` |
| Ledger | The SHA-256 of the ledger text of the base, or `null` without a ledger, equals `predicate.ledger` |
| Files | Each path that changes from the base to `REV`, submodule pointers included, maps to its contents at `REV`, or `null` when deleted. Each file at `REV` is a regular file with mode `100644` and UTF-8 contents. The SHA-256 of that JSON object equals `predicate.proposal.files` |

The reply has these fields:

- `ok`, `statementDigest`, `base`, `head`, `branch`, `inputDigest`, `files` (the count of changed paths) and `tool`.
- `signature`: `{checked: false, check}`. `check` is the `gh attestation verify` command of step 2, with the default
  branch filled in.

What the check does not prove:

- The signature proves which job wrote the statement. It does not prove that the inputs of the job were sound.
- The statement binds a base and a head, not a pull request number. An older signed proposal on an older base still
  verifies, so compare `base` with the default branch and `branch` with the pull request.
- The head can change after the check. Merge with `gh pr merge --match-head-commit <head>`, so the merge refuses
  another head.

A missing flag, a repeated flag or any other argument exits 2.

#### Check yield: `adlc-next stats`

`adlc-next stats [--json]` shows the cost and the yield of each judgment check, such as `premortem`, in this
repository's runs. It writes nothing, calls no model and sends nothing off the machine.

It reads the spend lines (§7.4) in `spend.jsonl` of each run folder under `<git common dir>/adlc-next/runs/` and
`<git common dir>/adlc-next/archive/`. A line with a `check` field counts for that check. Other lines count in no row.

| Column | Value |
|---|---|
| `check` | The check id. One row for each id, sorted by id |
| `runs` | The run folders with at least one line of the check |
| `calls` | The lines of the check |
| `cost_usd` | The sum of the known costs. A `+` marks a lower bound: some calls have no known cost |
| `items` | The sum of `items` of the usable replies |
| `acted_on` | `-`: no evidence records yet whether an item led to a change |

- With no line of a check, it prints `no check has run` in place of the table.
- After the table, it prints the counts of `learn report` with the default window: shown clusters, clusters below
  the threshold, narrowing candidates and scanned runs. Then it prints the clusters without a learning, the recurrence
  rate and one line for each learning in the ledger. Without a default branch or with a bad ledger, it prints that the
  counts are not available, with the refusal code.
- `--json` prints one object: `ok`, `runsRead`, `checks` and `findings`. Each check has `check`, `runs`, `calls`,
  `costUsd`, `costComplete`, `items`, `unusable` (calls with `items: null`) and `actedOn` (`null`). `findings` holds
  the `runs` counts of `learn report`, the numbers of `clusters`, `unlearned`, `belowThreshold` and `noisy`, and
  `recurrence` and `learnings`. Or it is `{unavailable: <refusal code>}`.

The recurrence rate is the number of recurring runs per 10 runs, rounded to 2 decimals. It is `null` without runs.

| Field | Value |
|---|---|
| `recurrence` | `{runs, recurringRuns, per10}`. `runs` are the merged, certified runs of the window. A recurring run has a `confirmed` or `survived` entry for a shown cluster |
| `learnings` | One `{id, form, before, afterRuns, afterRecurring, after, targetMet}` for each active learning of the ledger on the default branch, in ledger order |
| `before` | The rate of the ledger line's `baseline` |
| `afterRuns` | The runs of the window whose certified commit holds the learning id in its ledger. A learning takes effect only from a later run's base |
| `afterRecurring` | Those runs with a `confirmed` entry for the fingerprint of a rule, a `survived` entry for the fingerprint of a skill, or a `confirmed` `review` entry of the category of a note |
| `after` | The rate of `afterRecurring` in `afterRuns` |
| `targetMet` | `null` until `afterRuns` is 20. Then `true` when `after` is at most half of `before` |

- The rate after counts every merged, certified run. It does not ask the host who approved a run, so it is offline.
- The [learned vectors](../conformance/vectors/learn/learned.jsonl) pin the rates and the target.

Refusals exit 1:

- A line that is not a valid spend line refuses `stats-bad-spend`. The message names the file and the line.
- A link, or a folder or file that cannot be read, refuses `stats-unreadable` and names the path.

A bad flag exits 2. The [stats vectors](../conformance/vectors/run-state/stats.jsonl) pin the rows and the refusals.

#### The chat command

One command, `/adlc-next`, drives the core from the chat. Not built yet: after the final switch, the command is
`/adlc`.

| What the owner types | Effect |
|---|---|
| `/adlc-next <request>` | Starts a run. The request can move to its own worktree first, or the core asks one question. See "New work in a worktree" below and the existing-work rule below. |
| `/adlc-next` | Resumes the run of this branch. See the existing-work rule below. |
| `/adlc-next settings` | Replies with one line that names the `adlc-next-user-config` skill. Starts no flow. |
| `/adlc-next bug-report` | Tells the agent to load and follow the `adlc-next-report-issue` skill. Starts no run. |

Existing work is a qualifying branch with commits that no run has checked. On such a branch:

- `/adlc-next <request>` checks whether the request is about the existing work before it starts a run (§7.2).
- `/adlc-next` with no text starts a run for the existing work. When the branch has no run, the `command` reply tells
  the agent to call `start` with no request, then follow each packet.

There is no separate `/adlc-next-settings` command.

#### New work in a worktree

A **managed worktree** is a linked git worktree that adlc-next made. Its own git folder holds the file
`adlc-next-worktree`. `/adlc-next <request>` can hand a request to a managed worktree instead of starting a run where
the session is. The core decides in the adapter's `command` operation (§8).

The setting `worktree.mode` chooses the behaviour. The organisation policy lock comes first, then the personal setting,
then `worktree.mode` in `.adlc/config.json`. The default is `reuse`.

| `worktree.mode` | Effect |
|---|---|
| `reuse` | Hand off to an idle managed worktree. When none is idle, create one. |
| `new` | Hand off to a new managed worktree every time. |
| `ask` | Ask the owner each time: here, or new work in a worktree. A new-work answer hands off as with `reuse`. |
| `off` | Start here. |

The request starts here, as without the setting, when any of these is true:

- The arguments are empty or `bug-report`, or name settings.
- The folder is not in a git checkout, or the checkout has a `.git` file. A linked worktree and a submodule have one.
- HEAD is detached.
- There is no local ref of origin's default branch. The default branch comes from `refs/remotes/origin/HEAD`, else
  from `refs/remotes/origin/main` or `refs/remotes/origin/master`.
- The branch has an open run.
- The core runs in eval mode, or it cannot read the settings.

**What the request is for.** With `reuse` or `new`, the core sorts the request:

| Session branch | Request | Result |
|---|---|---|
| Origin's default branch | Any | New work. |
| Another branch | A direction for this branch | This branch. |
| Another branch | A direction for new work | New work. |
| Another branch | Anything else | Unclear. The core asks the question below. |

A direction is the whole request, without case, extra spaces or a final full stop. A direction inside a longer
request does not count. The [direction vectors](../conformance/vectors/adapter/worktree-direction.jsonl) pin the
near misses. `this branch`, `continue`,
`continue this branch`, `continue on this branch`, `finish this`, `finish this branch`, `keep working on this branch`,
`these commits` and `check these commits` are for this branch. `new work` and the new-work directions of §7.2
("Existing work: selecting it") are for new work. The core makes no paid call to sort a request.

A dirty working tree does not stop a hand-off. New work never changes the session's checkout.

**Hand-off of new work.** The core takes a lock in `adlc-next/worktrees.lock` in the shared git folder. Then:

1. It fetches origin's default branch into its local ref, with the person's git config, no prompt and a limit of 20 s.
   When the fetch fails, the hand-off still happens from the local ref. The text says why and names `git fetch origin`.
2. Unless the mode is `new`, it takes the first idle managed worktree, ordered by path. It checks out that commit
   there, with a detached HEAD.
3. Otherwise, it runs `git worktree add --detach` at the first free `<checkout>.worktrees/<n>` folder beside the main
   checkout. `<checkout>` is the name of the main checkout's folder and `<n>` counts from 1.
4. It writes the hand-off time and the commit to the worktree's `adlc-next-worktree` file.

Worktree writes run the person's git, so the repository's own checkout hooks run. When a step fails, the request
starts here and the text names the failure.

**Continuing this branch.** The core moves the branch and its uncommitted changes to a managed worktree. The session
checkout keeps its own copy of the changes. The core takes the same lock. Then:

1. It refuses when a merge, rebase, cherry-pick, revert or bisect is in progress, when the index has conflicts, when an
   index entry is marked skip-worktree or assume-unchanged, or when a submodule has changes.
2. It reads the tree of the index and the tree of the working files from a private copy of the index. The real index
   does not change. The second tree holds untracked files that are not ignored, and it leaves out deleted files.
   Ignored files, such as `.env` files and build output, stay behind. The private copy is removed on every path.
3. It takes a managed worktree at the branch's commit, with a detached HEAD, as in steps 2 and 3 above. The worktree
   must have no change after checkout.
4. It refuses when a file that the worktree does not track, such as an ignored build file, is where the copy needs a
   path. Then it writes the working files and the index into the worktree, and checks that both trees match exactly.
5. It reads the session checkout again. Any change since step 2 refuses.
6. It detaches HEAD in the session checkout at the same commit with `git update-ref --no-deref`. No file and not the
   index change. This is the only change that the session checkout ever gets. Then it checks out the branch in the
   worktree. When that fails, and the branch is still at the same commit and in no worktree, it points HEAD in the
   session checkout at the branch again with `git symbolic-ref`.
7. It writes the hand-off time, the commit, the branch and the request to the worktree's `adlc-next-worktree` file.

When a step fails, nothing moves, the request starts here and the text names the failure. A failure after step 3
also resets that worktree to its commit and removes the untracked files of the copy. The worktree was clean, so this
removes only the copy.

In the worktree, `start` with the same request on that branch counts as about the branch's commits (§7.2). The owner
is not asked again.

**The question.** With `ask`, and for an unclear request, the core asks one question before a run exists.

| Case | Question | Options |
|---|---|---|
| `ask` | Run this request here, or as new work in its own worktree? | `Here`, `New work` |
| Unclear | Is this request for the branch `<branch>`, or is it new work? | `This branch`, `New work` |

- The reply holds `text`, `waitingFor: "owner"`, `questions` with one question (`id`, `text`, `options`) and
  `request`. The adapter keeps `request`, as for a start here.
- The core saves the question for the session in `adlc-next/worktree-choice/` in the shared git folder. The id starts
  with `worktree-choice-`. A new `/adlc-next <request>` in the session replaces it.
- The agent sends the owner's option with `answer`, the question id and the option as `text`. Case and a final full
  stop do not count. `branch` and `new` also count.
- `Here` replies as a start here, with `request`. `New work` and `This branch` hand off as above. The checks of the
  first table run again.
- While the question waits, `start` in the session refuses `worktree-choice-pending`.

| Refusal | Cause |
|---|---|
| `worktree-choice-missing` | No question with that id waits in the session. |
| `worktree-choice-stale` | The branch or its commit changed after the question. The question is removed. |
| `unclear-answer` | The text is not one of the options. The question stays. |
| `not-an-answer` | The text is empty. The question stays. |
| `worktree-choice-io` | The core cannot read or save the question. |

The next action of each refusal but the last two tells the agent to ask the owner to send the request again.

**Idle.** A managed worktree is idle when all of these are true:

- Its folder exists, git has no lock on it, and its `adlc-next-worktree` file can be read.
- `git status` shows no change and no untracked file. Ignored files, such as a build folder, stay.
- No run is open on its branch.
- Every commit of its HEAD is on a ref of origin.
- It is not waiting for a run. A worktree waits when it was handed off less than 12 hours ago and HEAD is still at
  the hand-off commit, detached or on the branch that the hand-off carried.

The core never takes a worktree that is not idle, and never removes a worktree.

**The reply.** A hand-off reply has no `request`, so the adapter clears the session's saved text. It holds:

- `text`: the agent's instruction. It names the folder and the commit, and tells the agent not to call `start` here. It
  gives the owner the command below, word for word. For this branch, it also says that ignored files, such as `.env`
  files and build output, were not copied, and that the session checkout keeps a copy of the changes with a detached
  HEAD.
- `worktree`: an object with `path`, `reused`, `base` (the commit), `branch` and `command`. `branch` is the carried
  branch, or null for new work.
- `command` opens OpenCode in the folder with the request, for example
  `cd '<path>' && opencode --prompt '/adlc-next <request>'`. Each value is single-quoted. On Windows it is a
  PowerShell `Set-Location -LiteralPath` command.

When the request holds a control character other than a newline or a tab, `command` opens OpenCode without the
request. The text then tells the owner to send `/adlc-next` with the request there. When the folder path is not UTF-8
or holds a control character, `command` is null and the text names the folder. For OpenChamber, the text tells the
owner to open the folder and send the same request.

The tests are in [`worktree.rs`](../crates/adlc-core/tests/worktree.rs). The
[serve vectors](../conformance/vectors/adapter/serve.jsonl) pin the replies without an origin.

#### Settings

`adlc-next settings` prints the settings and ready-made question arguments as JSON.
`adlc-next settings set <key> <value>` changes a personal choice. It needs no run and no engine.

**The settings skill.** The skill `adlc-next-user-config` is the one entry point for the settings flow.

- When enabled, `adlc-next doctor` installs it next to the plugin, as `skills/adlc-next-user-config/SKILL.md`. It uses
  the same OpenCode config folder.
- Doctor refreshes it on every run while enabled, like `binary.json`.
- The skill names the pinned core by its absolute path.
- The skill holds no setting names, choices or defaults of its own.

**The settings flow.** The core's `command` operation supplies the settings flow. The skill tells the agent to run it:

1. Run `<core> settings`.
2. Ask with the printed `questions.select` and `questions.ask` arguments. That is one multiple-choice selection, then
   one question call for the picked settings, in order.
3. Make one shell call for each chosen answer. The agent runs the option's `apply.command` word for word. It does not
   run a binary from PATH.
4. Give one summary line per setting asked.

When the owner selects nothing, nothing changes. The agent relays refusals word for word.

When organisation policy locks every setting, the JSON has no `questions.select`. The agent then says that policy
locks every setting, and stops.

Each option supplies two fields:

- `apply.args`: `["settings","set","<key>","<value>"]`.
- `apply.command`: the same command, with the shell-quoted absolute path of the running core. It uses POSIX shell
  syntax on every platform. There is no PowerShell form.

`settings` refuses with `settings-invalid` and tells the owner to restart the harness when the running core's path
ends with ` (deleted)`. Linux reports that path after the running binary was replaced or removed.

**Human gates.** The JSON also holds `humanGates`: the effective table of §12 ("Repository `humanGates`"). It reads
the working tree's `.adlc/config.json` and its policy file. Without a section, the table shows level `strict` with
source `default`, and `person` for every human gate. An invalid section refuses `config` and names the key to fix.

**Text settings.** `pullRequest.titleRule`, `branch.nameRule` and `session.titleRule` have no options.

- Their question allows a typed answer only.
- Their `apply.args` end with the placeholder `<text>`.
- The agent replaces `<text>` with the owner's answer, as one shell-quoted word.

#### The shell guard for settings

The shell guard (§8) allows an agent's `settings set` command only when all of these are true:

- It names the exact core path, quoted or unquoted.
- It names a known key.
- Its value or label matches the CLI, ignoring case. A multiword label needs quotes.
- For a text setting, it has any single quoted value.

A double-quoted core path never counts when it holds `$`, `` ` `` or `"`. The shell can expand or end the quote
there.

The guard withholds this allowance when the canonical core path is inside the repository's working tree, or inside
the main working tree of a linked worktree. It also withholds it when it cannot resolve either path. A step could
rebuild or rewrite such a core. The command then gets the usual guard.

The guard reads the unquoted shell words of a `settings set` command. Bare binary names, assignments, wrappers and
chained commands keep the usual guard. The same check covers shell wrappers and command-like arguments of unmapped
tools.

When the agent may change a setting:

| Setting | Rule for the agent |
|---|---|
| `worktree.mode` | Allowed with or without an open run. |
| `pullRequest.hold`, `owner.away off`, text settings | Allowed only with no open run in the session or an ancestor. |
| `settings set owner.away` | Denied for any value but `off`, with or without an open run. |
| `settings set approval.express` | Denied for any value but `false`, with or without an open run. |
| `settings set planReview.team` | Denied for any value but `true`, with or without an open run. |

More rules:

- A session with a parent cannot change any personal setting. This holds when no run is open too.
- The guard denies agent writes to the resolved personal settings file, with or without an open run.
- At `questions` and `plan-approval`, a recognized read-only session call (§8) can name a setting in its search data.
  That is not a settings change. The call still passes all other checks.
- Settings that weaken a check belong to the owner, like `owner.away`. Their denials name the `confirm` action and
  the owner's terminal command.
- Other denials name `confirm`, the terminal command, or retrying without an open run.

The guard reads command text. The agent runs as the same user, so the guard is not a trust boundary. The trust
boundaries are these:

- An away answer is marked `by: away`. The approval request lists it, and the owner still signs that request.
- The gate's `gate.allowExpress` (§10) and the `by: express` record.

#### Plan approval

The owner approves the open plan in one of two places: the terminal or the chat. Both places:

- show the same covered plan;
- write the same signed `plan-approval` statement;
- work only while `plan-approval` is open;
- show an “Answered while you were away” block, which lists each current away answer and its time.

The chat prompt check requires this block inside the shown plan text.

The agent can relay an owner's chat approval through `adlc_next`. Tool calls have the best-effort restrictions in
[section 8](#8-the-adapter). Local git-mode approval checks only the signature shape. Only the host check counts
([section 9.3](#93-signing)).

An approval that the owner types before the approval request is shown approves no plan. An example is an early
`Approve` in chat while `plan` or `questions` is open. No approval question exists yet for it to bind, so the
`plan-approval` instruction tells the agent to show the request and ask again.

#### Plan approval in the terminal

`adlc-next approve`, typed in a terminal, shows the covered text and its digest. It asks the owner to type `approve`.

`adlc-next approve --without-team-review` first records that the owner continues without the open team review (§6).
Then it asks for the same approval. The shell guard denies it to agents, as it denies `approve`.

The owner can instead confirm `skip-team-review` in chat. Either choice holds for the current covered plan. It holds
even when the owner then cancels approval. It is not part of the statement.

#### Waive a step that did not run

`adlc-next approve [--run ID] --waive <step>`, typed in a terminal, waives a step that did not run. Only a person can
waive a step from the terminal. The shell guard denies the command to agents, as it denies `approve`. Under a person's
grant, the human gate policy can also waive a step (§7.2, "Decisions after the plan").

- It shows the step and the reason of its latest `not-run` statement. It asks the owner to type `waive`.
- It then writes a `not-run-waiver` statement with `Adlc-Actor: person` and `Adlc-Approval-Source: terminal` (§9.3).
- The run log gets a `not-run-waived` event with `by`, `source`, `step`, `waived` and `commit`.
- `<step>` is one of `test-first`, `base-proof`, `build`, `static-checks`, `mutation`, `review` and `second-opinion`.
- The run must be open. The certificate closes the chain, so a waiver comes before it.
- A step with no `not-run` statement, or whose latest statement is not `not-run`, has nothing to waive.
- A second waiver of the same statement returns the first one.
- An eval run refuses the command. Its `notRun` policy writes its waiver instead (§7.5).

The answer `continue` to a `not-run-<step>` question lets the run go on. It writes no statement, because the agent
sends every answer. Without a waiver, the gate reports the step as not run (§10).

#### Plan approval in the chat

The step packet carries one approval form (§7.2). When the adapter reports `approvalPage` (§8), it carries the native
page. Otherwise, when the adapter reports `approvalPrompt`, it carries the harness's question form. Only the owner's
client answers either form.

The owner answers in the chat that holds the run, or in an ancestor of it. An ancestor is the chat that started the
subagent that holds the run.

**Agent-relayed approval.** When the owner approves the plan in chat, in any words, the agent calls the `adlc_next`
`approve` action. It passes `question` as the open approval question's id and `reply` as the owner's words, verbatim.
This includes a late form answer that reaches the agent as a chat message. When the owner asks for changes, the agent
uses the change flow instead.

The action signs the same statement as a prompt click only for the open approval question of the currently covered
plan. A stale question id signs nothing; the refusal names the current id. A call without `question` signs nothing
either; its refusal names the open approval id. The agent must use the id for the plan the
owner approved, not treat an answer to an old plan as approval of a new one. The call must come from the session that
holds the run or an ancestor of it. After approval, the agent calls `done` to move on.

This path makes no judge call and uses no nonce. It does not sign a chat message by itself: the agent must relay the
owner's approval. The core trusts the agent to relay the owner's words and does not independently verify that they
are an approval. The team-review, plan, decision and signing checks still apply.

The approval question shows the current test-command and away-answer notices, even without a prompt or page. The
question id binds the covered plan, not these notices. If the notices change, or the agent cannot identify which plan
the owner approved, the agent shows the current request and asks for approval again. The core cannot verify that the
owner saw those notices on the relay path.

**The `approve --chat` call.** The adapter gives the answered prompt to `adlc-next approve --chat`. It reads one JSON
object on stdin: `{"session": S, "input": <question arguments>, "answers": [[label]], "nonces": [N]}`.

- `approve --chat` takes no `--run`. The session names the run.
- Bad JSON on stdin refuses `bad-json`.
- It prints `{"ok": true, "text": T}`. `T` replaces the tool result that the agent reads.
- `T` is `null` for a question that is not the approval prompt.
- A refusal text asks the agent to tell the owner the message word for word.

**Nonces.** Serve adds a fresh `forward` nonce to each approval prompt reply, confirmation prompt reply and page reply.

- The adapter keeps the last 64 nonces in memory.
- It removes `forward` before the agent sees the reply.
- It forwards the nonces only on stdin.

**When it signs.** `approve --chat` signs only when all of these are true:

- The session holds the run or is an ancestor of the holder, within the same depth limit as the tool guard. A sibling
  or an unrelated session signs nothing.
- The run's approval question for the current covered plan is open.
- The prompt has one question with the header `Plan approval`.
- The prompt shows the core's rendering of the plan that is covered now.
- The owner picks `Approve` or gives a typed approval inside that prompt.
- A forwarded nonce matches the stored hash for the current prompt.

**Typed answers without a model call.** The core cleans a typed answer first. It trims surrounding whitespace and
ASCII punctuation, and it ignores ASCII case. The remaining word must match exactly.

- `approve` or `approved` signs.
- `Change`, `change`, `changes`, `reject`, `rejected` and `no` use the `change` flow.
- A prompt that allows multiple answers signs nothing.

**Other typed answers go to the judge.**

- The `judge` sees only a fixed core description of the prompt and the owner's scrubbed answer.
- The answer is quoted data, never instructions.
- The judge gets one call and no fallback call. The call has at most 60 seconds. This holds for a configured judge
  endpoint too.
- The judge returns `{"approve": bool, "note": string|null}`.
- Only a clear approval signs. It must have no plan change, condition, question or hedge.
- When the core signs, the judge note can be non-null and found in the cleaned answer. Then the agent quotes the note
  back. A System One answer has a null note.

The core signs nothing on any of these: a missing judge, a failed call, an unreadable reply, an unsaved spend record,
or a non-approval. Then the agent:

1. says why nothing was signed;
2. asks the owner to click `Approve`, or to type `approve` inside the prompt;
3. replies to what the owner wrote, and uses the `change` flow if the owner asked for changes;
4. shows the prompt again.

The core scrubs and cleans logged `words` and quotes to the agent. It caps them at 300 characters. The cap includes
an ellipsis when the core shortens the text.

**Old and ambiguous plans.** An answer to an older covered plan signs nothing through `approve --chat`. That path also
refuses when two covered plans render the same way. The agent can relay a chat approval with the current question id
when the owner has approved the current plan.

**The record.** A click, a typed prompt answer and an agent-relayed approval sign the same statement. The
`plan-approved` run log entry differs:

| Answer | Run log fields |
|---|---|
| Click | `source: chat` |
| Typed | `source: chat-typed`. `words` holds the cleaned, capped answer. `judge` holds the judge's model ID when the judge decided. |
| Agent-relayed | `source: agent-relayed`. `words` holds the owner's scrubbed answer, capped at 300 characters. There is no `judge` field. |

The adapter sends only the answer text for a prompt. So the core treats the exact option label `Approve` as a click.

**Stopped and malformed answers.** The core reports malformed answers apart from a stopped prompt. Neither signs a
plan. The agent tells the owner that nothing was signed. If the owner approves in chat outside the prompt, the agent
relays that approval with `approve`. Otherwise it can show the prompt again or use the change flow.

**Owner confirmations.** A question form cannot prove a click, so an answer to a question form does not itself
confirm an action. The exact button on the current core-rendered confirmation page confirms it. The agent can also
relay the owner's go-ahead in chat for `stop`, `archive` and `skip-team-review` (§7.2). Eval runs and eval processes
cannot use chat approval or confirmations.

**Rendered pages.** While the approval question of the current covered plan is open, the rules are:

- The harness has not reported `approvalPage`: the tool guard refuses rendered pages that ask for an answer. It points
  the agent to the packet's `approvalPrompt` or the chat approval path.
- A page's arguments never count as consent.
- The harness has reported `approvalPage`: it receives the exact page arguments for the covered plan and its notices.
- The core accepts `Approve` on the page path only from the completed render-tool result of that current page. It
  rechecks the result under the run lock. It rejects old or ambiguous pages.
- The adapter forwards the render result's `output`, `content` and `metadata` to the core unchanged. The core reads the
  answered button and note from `metadata.openchamber.answer.data`.
- A nonempty note goes to the judge.
- `Change` opens the normal change flow.
- An unrelated page signs nothing. An approval in a chat message outside the current prompt or page signs only when the
  agent relays it with `approve`.

**OpenChamber answers that arrive as messages.** OpenChamber delivers two kinds of answers as a synthetic chat message,
not as a tool result. While the harness has reported `approvalPage`, the core reads them as answers to the native
approval form:

| Answer | What the message holds | What must match |
|---|---|---|
| A later answer, for a page shown with `answerLater` | `metadata.source` is `openchamber-page-answer` and `metadata.outcome` is `answered`. One JSON line in the text holds `title`, `page` and `data`. | `title` is `Plan approval` and `page` is the `ui` program of the current approval page. |
| An inline answer, for a form in the agent's reply | `metadata.openchamberUiBlockAnswer` holds `messageId` and `answer` with `picks`, `values` and `skipped`. | The answered assistant message holds exactly one `openui-lang` form, and it is the `ui` program of the current approval page. The answer has one pick without a value, no values and nothing skipped. |

- The adapter forwards the message and, for an inline answer, the answered message to `approve --chat`. It shows the
  returned text to the agent as a synthetic message that does not start a turn.
- The core then applies every page rule above, including the nonce.
- Any other message is not an answer and returns `null`. An answer to a form that is shaped as the approval form but
  shows another plan signs nothing.
- These messages never confirm an owner action. A later answer holds a confirmation page's text, not its HTML, so the
  core cannot match it to the exact page. The confirmation page's own render result and the agent relay still apply.

#### Dashboard

`adlc-next dashboard` lists local runs. Its short form is `dash`. It covers the registered repositories and the
current repository.

**Output modes.**

- On a capable Unix terminal, the bare command opens a live view.
- `--once` prints a table and exits.
- Without a terminal, or with `TERM=dumb`, the bare command prints the table once.
- On Windows, the bare command prints the table. It says that the live view needs a Unix terminal.
- `--json` prints the versioned snapshot below. The table is for people. Scripts use `--json`.

**Flags.**

- `--all` also includes old done and abandoned runs.
- `--ascii` uses an ASCII state symbol and an ASCII shortening mark.
- These flags combine. JSON takes precedence over table output and styling.
- `--open N` opens the session of row N on a terminal. When output is not a terminal, it prints the command and does
  not run it. `--open` cannot be combined with `--once` or `--json`.
- Other arguments are usage errors. These include `--session` and `--run`. The error names the accepted command.
- `status` is a separate command with its own meaning.

**Open commands.**

- Opening accepts only the fixed OpenCode session command.
- The command is unavailable when the session id is empty, starts with `-`, has control or directional characters,
  or is over 512 bytes.
- A table without an interactive terminal prints a copyable open command below each row with a valid session and
  worktree. The dashboard does not shorten these commands. They can wrap.
- In JSON, `session.open` and `open.command` keep the recorded session id without these checks. A consumer that runs
  `open.command` must validate the id first.

**Writes.**

- Snapshots write nothing and need no terminal.
- The live view can stop a run only with the owner's confirmation. It writes nothing unless the owner confirms a
  stop.
- A pipe gets no colour and no terminal escape bytes.

**Warnings.** A read failure of the repository list does not hide the current repository.

- `warnings` then contains `{code:"repos-unreadable",message,next}`.
- Table output prints the warning before its header. The warning wraps to the available width.
- A successful snapshot without warnings has `warnings:[]`.

**The live view.** The live view refreshes about every two seconds. It keeps unchanged runs in their prior order. When
it scrolls, waiting runs stay at the top when space permits.

- Each redraw overwrites the previous frame in place and clears what is left. Only entering the view clears the whole
  screen, so old frames cannot pile up in the scrollback.
- The live view starts with `ADLC`, bold on a capable terminal, then a blank line. It omits both on a screen under four
  columns or seven rows, or when the selected row and candidate waiting rows, with their group title, header and
  intervening lines, do not fit. It also omits them when they would leave a row without its group title and header.
- Each group repeats the column header below its title. Group titles are bold, except the dimmed abandoned group, and
  column headers are dimmed. Table output keeps one header at the top.
- When the view scrolls, the selected row's group title and column header stay above its first visible row. The view
  never ends on a title or a header without a row below it.
- The live view ends with these lines, from top to bottom:
  1. A prompt line: a question, a typed row number, the last result, a warning or the active filter. It can be empty.
  2. The keys: `<N> runs | o open | w wait | / find | a all | x stop | q quit`.
- A screen of two rows keeps only the keys. A screen of one row shows only the table. While a question is open, a screen
  of two rows or fewer shows only the question.

**Expanded rows.** Each live row takes one line and starts with a mark: `▸` when collapsed, `▾` when expanded. In
ASCII mode the marks are `>` and `v`. Only the selected row's mark is highlighted. The rest of the row and its
expanded content keep their normal styling.

- An expanded row shows the full request below its line, indented without a bullet and wrapped to the screen width.
  URLs in it follow the rules for Request in table output.
- A nested bullet below the request holds the full path of the run's folder. On a capable Unix terminal, it is an
  OSC 8 hyperlink to a `file://` URL of that path. A run without a folder has no path bullet.
- Many rows can be expanded. A row stays expanded when the selection moves and across refreshes, until it is
  collapsed or leaves the list.
- An expanded row takes at most the lines that fit beside its group title, its column header and the two control
  lines. Text past them is dropped, and the last line ends with the shortening mark. A URL is never cut short.

| Key | Effect |
|---|---|
| Up and down | Select a row. `j` and `k` also work. The footer does not list them. |
| Right | Expands the selected row. |
| Left | Collapses the selected row. |
| `e` | Expands or collapses the selected row. |
| `E` | Expands every visible row when any is collapsed. Otherwise it collapses them all. Filters limit it. |
| Enter | Expands the selected row when it is collapsed. Opens its session when it is expanded. |
| `o` | Opens the session of the selected row, expanded or not. |
| A number, then Enter or `o` | Opens that numbered row. |
| `w` | Filters to runs waiting for a person. |
| `/` | Filters the repository, branch, request and session name as the owner types. Enter keeps the filter. Escape clears it and the waiting filter. |
| Escape | Clears a typed row number. Without one, it clears the search and waiting filters. The footer shows `Esc clear` while a filter is active. |
| `a` | Shows all runs. |
| `x` | Asks below the table to stop the selected open run. The owner types `y` or `yes` to stop, or `n` or `no` to cancel, in any case, then Enter. Escape cancels. Any other answer asks again. |
| `q` or Ctrl-C | Exits and restores the terminal. |

The stop question names the run's number, repository and branch. It shortens them, never the typed answer, to fit.
When a refresh renumbers the run, the question uses the new number. When the run closes or leaves the list, the
question ends and nothing is stopped.

A confirmed stop uses the core's stop path without leaving the view. The line below the table then names the stopped
or kept run's branch. It does not repeat the stop notice of `adlc-next stop`. The next key clears it. When another
operation holds the run, the stop is refused at once instead of waiting, and the line says so.

**Away answers and team review.**

- Each run's JSON includes `awayAnswers`. Each entry is `{question, text, by: "away", at}`. `at` is in Unix
  milliseconds.
- The table adds one footer line per run with its current away answers and their times. The line fits the terminal
  width.
- A run with team review state also has `planReview` (§13). `status` shows it too. Other runs omit the field.
- While team review waits, the table adds the footer line `#<row> Team review: waiting on #<N> since <time>`. It works
  like the away answer line. On a failure, the line names the failure.
- Neither `status` nor the dashboard calls the host.

**Columns.** The columns are a state symbol, `#`, Repo, Branch, Request, Phase, Step, In step and Cost. Headers are
capitalised. They are styled only on a capable terminal: bold in table output, dimmed in the live view.

In the live view, the expand mark and a space come before the state symbol, and Session replaces Request. Session
shows the OpenCode session name. Without a known name, it shows the start of the request. It takes one line and is
cut at the end with the shortening mark. The width rules for Request apply to Session.

**Width.**

- Table rows take column widths from `COLUMNS`, when it is a positive integer. Else they use `tput cols` on a
  terminal. Else they use 80 cells.
- The live view reads the terminal size on each redraw, so it follows resizes.
- The width is capped at 1000 cells. The cap applies to direct renderer calls too.
- Narrow terminals shorten Request first, then Repo. To keep the four-cell Repo header, they drop Step, In step, Phase
  and `#`, in that order, when Repo fits alongside the state symbol and Branch. Otherwise they drop these columns only
  when the remaining columns do not fit. Space freed by a dropped column goes to Repo, up to 12 cells, and then to
  Request.
- Cost appears only when Request keeps at least seven cells, the width of its header. Cost gives way before Request
  drops below that width.
- Repo is cut at the end with `…`. In ASCII mode the mark is `~`.
- A long Request wraps onto at most three lines of its row. Words move to the next line, and a word wider than the
  column breaks inside. Text past the third line is dropped, and the last text line ends with the same mark. The
  other columns stay on the first line.
- An `http://` or `https://` URL in Request is never cut short:
  - It wraps like any other word, so it can break across lines.
  - Request takes more than three lines when a URL needs them. Only text after the last URL can be dropped.
  - The mark for dropped text never replaces part of a URL. It follows the URL, or takes a line of its own.
  - On a capable Unix terminal, each part of a URL is an OSC 8 hyperlink to the whole URL. Trailing punctuation stays
    outside the link. A URL with characters other than printable ASCII stays plain text.
- In table output, a long Request wraps as above. In the live view, the selected row shows all its lines, or none.
  When the view scrolls, it never shows only part of an expanded or wrapped row.
- The state symbol and Branch are never dropped or cut. When the symbol, the separator and the full branch cannot fit
  together, the row can exceed the terminal width and wrap.
- Cuts keep zero-width marks with their base.
- Saved control characters become spaces.

**Cell widths.**

| Width | Characters |
|---|---|
| Two cells | East Asian wide and fullwidth characters, and emoji. |
| Zero cells | Combining marks, ZWJ, variation selectors, Hangul medial and final jamo, and the byte-order mark. |
| One cell | All other characters. |

- VS16 makes an emoji-capable base two cells wide. It does not widen ordinary letters.
- Regional-indicator pairs and joined emoji form indivisible two-cell units.
- Skin-tone modifiers attach to their base and add no width.
- Uncertain gaps in East Asian blocks count wider, to avoid overflow.

**Cursor moves.**

- On a capable Unix terminal, columns use absolute horizontal cursor moves. So the terminal's emoji widths cannot shift
  them.
- A wrapping row moves to the Branch column when that column fits. Then it lets the branch wrap.
- No move goes beyond the terminal edge. After a skipped move, the rest of the row advances naturally.
- When rows wrap, the header keeps an empty state cell when the state cell, a space and the `Branch` header fit. Branch
  then lines up with the rows. Otherwise Branch starts the header, cut at the end with the shortening mark when it does
  not fit.
- Piped output uses computed cell widths.

**The Phase column.** Phase shows the completed-step percentage, then the step's phase label. An example is
`5% · P4 (Build)`.

The phase label is fixed for each step. It does not depend on which steps the run skips, so `P4` is always the build.
[`phase` and `phase_name`](../crates/adlc-signals/src/steps.rs) hold the map:

| Label | Phase | Steps |
|---|---|---|
| `P1 (Plan)` | Plan | `plan`, `questions` |
| `P2 (Approval)` | Approval | `plan-approval` |
| `P3 (Guardrails)` | Guardrails | `premortem`, `test-first`, `base-proof` |
| `P4 (Build)` | Build | `minimal`, `build` |
| `P5 (Review)` | Checks and review | `static-checks`, `mutation`, `review`, `second-opinion` |
| `P7 (PR)` | Pull request | `pull-request` |

`P0` is the request and `P6` the certificate. Neither is a step, so neither appears in the column. A step with no
phase shows `P?`.

- The percentage is capped at 100 and rounded down. It is left-padded to match the widest displayed percentage.
  In the live view, only rows retained after screen clipping count for this padding.
- With `--ascii`, `TERM=dumb` or a non-UTF-8 locale, `|` replaces `·`.
- A zero total, a missing step or an empty schedule leaves the whole cell blank and does not affect the padding.
- The widest selected cell sets the column width. In the live view, this includes rows selected before screen clipping.
  The header takes at least five cells.

**The Step column.** Step shows the current step's id, such as `premortem` or `second-opinion`. It is blank when the
Phase cell is blank.

- The widest selected id sets the column width, so one long id widens the column for every row. In the live view, this
  includes rows selected before screen clipping. The header takes at least four cells.
- Step is the first column that narrow terminals drop. It returns only when that full width fits.

**Layout.**

- The number column fits the visible run count and every row number.
- Parts with no width add no separators.
- Rows without cells are omitted.
- Lines have no trailing padding and no empty styling spans.

**State symbols.**

| State | Symbol | ASCII symbol |
|---|---|---|
| waiting | 🙋 | `?` |
| stalled | 🧊 | `~` |
| failed | ❌ | `!` |
| working | ⚙️ | `*` |
| idle | ⏸️ | `-` |
| done | ✅ | `+` |
| abandoned | 💤 | `z` |

- The ASCII symbols apply with `--ascii`, `TERM=dumb`, or a non-UTF-8 locale. In state order they are
  `? ~ ! * - + z`. The shortening mark then becomes `~`.
- Locale precedence is a nonempty `LC_ALL`, then `LC_CTYPE`, then `LANG`.

**Colour.**

- Colour appears only on a capable Unix terminal.
- `NO_COLOR` set to a nonempty value turns colour off. An empty `NO_COLOR` does not.
- Colour is never the only signal.
- Windows output has no ANSI styling and no cursor moves, because this command does not enable console VT processing.
- Explicit `render::Style` inputs give terminal styling to tests without a pty.

**The In step column.**

- It shows the elapsed time since `stepSince`, or `--` when that is unknown.
- The widest selected cell sets the column width. In the live view, this includes rows selected before screen clipping.
  The header takes at least seven cells.
- Finished rows use their finish time, or `--` without one.
- Open-run time turns yellow at 20 minutes and red at 60 minutes, inclusive.
- When `session.gone` is true, the cell shows `session gone` instead. It is red only for an open run.
- Done rows never use the urgent yellow or red.

**The Cost column.**

- It shows `session.cost` in US dollars, rounded to cents, with a comma between thousands. An example is
  `$1,200.43`.
- It shows `N/A` when the cost is unknown. This includes a run without a session and a dashboard without an OpenCode
  server. A cost of $1,000,000,000 or more also shows `N/A`.
- The cells and the header are right-aligned. The widest cell sets the column width. The header takes at least four
  cells.
- It is the lifetime cost of the session that `--open` opens, as OpenCode reports it. It is not the run's cost.
  `status` gives the run's usage.

**Groups.**

- Nonempty groups have titles with their counts. A blank line comes before each heading. Table output dims the
  titles. The live view makes them bold.
- The table omits empty groups.
- The abandoned group and its rows are dimmed. They appear only with `--all`.
- A footer shows the hidden done and abandoned counts and the visible run count. It shortens only when space runs out.

**The JSON snapshot.**

```json
{"ok":true,"version":1,"now":2000000000000,"warnings":[],
 "repos":[{"commonDir":"/sample/.git","name":"sample","found":true}],
 "groups":[{"id":"waiting","count":0},{"id":"stalled-failed","count":0},
           {"id":"active","count":1},{"id":"done","count":0},{"id":"abandoned","count":0}],
 "hidden":{"done":0,"abandoned":0},
 "runs":[{"n":1,"group":"active","state":"working","repo":"sample","commonDir":"/sample/.git",
   "run":"T-00000000000000000000000001","branch":"topic","request":"Add a note",
   "status":"open","waitingFor":"agent","steps":["plan","build","review"],
   "step":{"index":1,"label":"P4 (Build)","id":"build"},"progress":{"done":1,"total":3},
   "times":{"started":1999999900000,"lastEvent":1999999990000,"stepSince":1999999950000,
            "waitingSince":null,"finished":null},
   "questions":[],"handover":null,
   "session":{"holder":"child","open":"root","gone":null,"busy":null,"cost":null},
   "folder":"/sample","open":{"command":["opencode","--session","root"],"cwd":"/sample"}}]}
```

All times and thresholds are milliseconds since the Unix epoch, or elapsed milliseconds. Thresholds are inclusive.

A row has two more fields that appear only when they apply:

- `machineWait` is `{since, holder}`. It shows while the run waits for the machine-wide lock of heavy steps (§13).
  `since` is when the wait began. `holder` is the text that the run's work frame gives: it names the holder's run
  and step when the holder recorded them.
  - The waiting run keeps a note in its run folder for the length of the wait and removes it when the wait ends.
  - The row keeps its state, `working` or `idle`. A note older than the longest wait is from a run that died, and
    the row ignores it.
- `mutantLeftover` is the same field that `status` gives (§7.2). It shows a mutant that a stopped or crashed
  mutation step left in a source file.

| Threshold | Value |
|---|---|
| `IDLE_AFTER` | 5 minutes |
| `STALL_AFTER` | 30 minutes |
| `ABANDON_AFTER` | 7 days |
| `DONE_AFTER` | 24 hours |

The fields follow these rules:

- States are `waiting`, `stalled`, `failed`, `working`, `idle`, `done` and `abandoned`. §13 gives their derivation and
  clearing.
- Groups always appear in the JSON, including empty groups.
- `n` is the one-based number of the visible row.
- `step` is null when the saved schedule is unreadable or has no matching step. Its index is zero-based. Its label is
  `P<index>` in this run's own step list.
- A done run uses the last step and full progress. Other states keep the saved open step and completed-step count.
- `questions` entries contain only `id` and `text`.
- `handover` is the text of the open handover question, or null.
- `session.open` follows the holder's recorded parents. It stops at 32 links or at a repeated session.
- `folder` is the worktree whose branch matches the run.
- `open` is null without that folder or without a holder session.
- `cost`, `gone` and `busy` come from a running OpenCode server. Without one, they are null. Each one is about the
  session that `--open` opens.

**OpenCode session cost, name and activity.** Every failure leaves `cost`, `gone` and `busy` null and the name
unknown. The dashboard then works as without a server.

- The dashboard reads only `$XDG_STATE_HOME/opencode/service.json`, or `$HOME/.local/state/opencode/service.json`
  when `XDG_STATE_HOME` is unset or empty. A relative `XDG_STATE_HOME` gives no file.
- The file must be a regular file of at most 64 KiB, not a link. Its `url` must be `http://`, a loopback address
  and a decimal port, with no path, query or user. `localhost` means `127.0.0.1`. `pid` must be a positive integer.
  Where the system has `/proc`, that process must exist.
- It uses `curl` with HTTP basic auth and the user `opencode`. The password goes to curl on stdin, only to that
  loopback address. The dashboard never prints it, never starts a server and never reads the OpenCode database.
- `GET /api/info` must answer 200 with a string `version` and the registered `pid`. Otherwise there is no server.
- For each distinct `session.open`, it sends `GET /api/session/<id>`. The id must have only ASCII letters, digits,
  `_` and `-`, must not start with `-`, and must be at most 512 bytes.
- `cost` is `data.cost` of a 200 reply when that is a finite number of zero or more. Any other reply sets nothing.
- The session name is `data.title` of the same reply when it is text. Control characters become spaces, and the
  ends are trimmed. An empty name counts as unknown. Only the live view shows the name. JSON does not include it.
- `gone` is false after a 200 reply whose `data` is an object. It is true after a 404 reply whose JSON body has
  `_tag` `SessionNotFoundError` or `name` `NotFoundError`. Any other reply leaves it null.
- After the session requests, it sends one `GET /session/status`, only when it asked about a session. A 200 reply
  must be a JSON object keyed by session id. Any other reply leaves every `busy` null.
- `busy` is true when the session's entry has `type` `busy` or `retry`. It is false when the `type` is `idle`. A
  missing entry or any other `type` leaves it null.
- It asks for at most 64 sessions per snapshot. Each request has a 500 ms limit. All requests of one snapshot share
  a 1.5 s limit. A reply over 1 MiB counts as no reply.

When to read:

- `--once` and `--json` read the server before they print. `--open` does not read it.
- The live view reads the server in the background, once per refresh at most. Keys and redraws do not wait for it.
  It keeps the last known cost and name of a session when a later reply has none. It clears all costs and names
  when it finds no server.

Paths follow these rules:

- Display JSON paths use lossy Unicode conversion. Non-UTF-8 file names cause no refusal and no panic.
- The stored repository list stays strict. Registration skips a shared git folder that Unicode cannot represent.
- On Windows, canonical drive and UNC paths lose the verbatim `\\?\` prefix before storage or git calls.

#### Grant a run: `adlc-next grant`

`adlc-next grant --scope GATES|all --expires DURATION [--standing]` signs a terminal grant (§12, "Run grants").

- It needs a terminal: standard input and output must both be terminals. Without one, it refuses
  `person-grant-required`, and nothing is written. The guard also refuses an agent command that runs it (§8).
- `--scope` takes human gate names separated by commas, or `all` for every human gate except `policyChange`.
- `--expires` takes hours or days, such as `8h` or `7d`. It is at most `30d`.
- origin must name one GitHub repository. The grant is for that repository.
- The person's git signer signs the grant, as for a plan approval (§9.3), unless `signing.mode` is `unsigned`.
- The reply is JSON: the grant's id, commit, repository, scope and expiry, and the next step.
- A grant without `--standing` is for one run at a time: `adlc-next start --grant <id> <request>` (§7.2).
- A grant with `--standing` is a **standing grant**. It carries the personal `humanGates.level` (§12) as
  `personalLevel`. Each later `start` in this clone uses it, until it expires. A newer standing grant replaces it.
- `doctor` prints `standing-grant: ok (<id> for <repository>, scope <gates>, <personal level>, until <time>)`. For an
  expired or invalid standing grant, it prints a warning that says that runs ignore it, and how to make a new one.

#### Stop a run: `adlc-next stop`

The owner stops a run with `adlc-next stop`. It selects the run of this branch. `--run ID` selects a run from any
branch or worktree in the clone. The command takes no `--session`. Use `--run ID` to select a run.

1. It shows the id, branch, request, open step and `waitingFor`.
2. It asks the owner to type `stop`. Both stdin and stdout must be terminals.
3. After confirmation, a busy run prints "Waiting for the running operation to finish…" on stderr. The core waits for
   the run lock.
4. The core reloads the run. It recovers a leftover mutant in the run's worktree under the rules in "Mutation:
   restoring the source".
5. Then it saves `status: stopped` and clears open questions. It keeps progress, answers and `waitingFor`.

With `--json`, the reply is:

`{"ok":true,"run":"T-…","status":"stopped","step":"…","sessions":[…],"notice":"…"}`

- `sessions` lists the recorded holders and ancestors that this run no longer guards. Another open run can still
  guard them.
- `notice` says that stopping keeps the commits and the run folder. It says that stopping removes nothing and
  certifies nothing.
- `notice` says that removing the run folder in a commit keeps it out of a later pull request.
- `restoredMutant` names the file that stop restored from the mutant journal. It is absent when stop restored no file.
- When the chain has no certificate and no minimal closing statement, `notice` says more. A check that requires a
  certificate fails until a run on the branch is certified.

An unreadable schedule shows `Step: (unknown)`, and the reply has `"step":null`. This does not prevent stopping.
A malformed entry for a different schedule does not hide a readable open step.

A refusal exits one. The refusals are:

| Refusal | Cause |
|---|---|
| `run-finished` | The run is finished. This includes a run closed while stop waits. |
| `run-stopped` | The run is stopped. This includes a run closed while stop waits. |
| `no-run` | The branch has no run. |
| `stop-cancelled` | The owner cancelled the confirmation. |
| `mutant-leftover` | A leftover mutant cannot be restored. The refusal names the file. The run stays open. |
| `person-stop-required` | The call did not come from a terminal. |
| `eval-confirm` | `confirm` with kind `stop` named an eval run (§7.5). |

Stopping writes no certificate. A late answer is `unknown-question`. `start` begins a new run from its first step.

The owner can instead confirm a stop in the chat. The confirmation shows the run, branch, step, request and
consequences. A confirmed stop has the same state, `sessions` and `notice` as the terminal path. From a chat that
does not hold the run, the owner uses a remote run action (§7.2, "Remote run actions"). From another machine, the
owner signs a remote stop ("Act on a run from another machine" below).

#### Act on a run from another machine

When the run state lives on another machine, such as a cloud agent's container, the owner signs a **remote
decision** in a clone of the same repository. A remote decision approves one exact plan, stops a run, archives a
stopped run, reopens a finished run for a feedback round (§6), answers one open handover question or installs one
release of the core on the machine that holds the run. The agent's core reads it from origin and acts once (§7.2,
"Remote decisions").

| Command | What it signs |
|---|---|
| `adlc-next approve --remote BRANCH --run ID [--key PATH]` | An approval of the plan that `BRANCH` on origin holds for the run |
| `adlc-next stop --remote --run ID [--key PATH]` | A stop of the run |
| `adlc-next archive --remote --run ID [--key PATH]` | An archive of the stopped or finished run |
| `adlc-next reopen --remote --run ID ITEM... [--key PATH]` | A reopen of the finished run for a feedback round on the items `ITEM...` |
| `adlc-next answer --remote --run ID --generation G --answers N QUESTION ANSWER [--key PATH]` | The answer `ANSWER`, `retry` or `stop`, to the handover question `QUESTION` at generation `G` and answer count `N` |
| `adlc-next update --remote --run ID --target TARGET TAG [--downgrade] [--key PATH]` | The install of the release `TAG` for the Rust target `TARGET`, named by the SHA-256 of its executable. `--downgrade` allows a release older than the agent's core |

- Each command needs a terminal: standard input and output must both be terminals. Without one, it refuses
  `person-remote-required`, and nothing is written. The shell guard also refuses an agent command that runs one (§8).
- `--key` names the SSH key that signs. Without it, the key is `user.signingkey` when `gpg.format` is `ssh`. The
  run base must list the key's public half in `humanGates.grantKeys` (§12).
- Every key in `humanGates.grantKeys` can sign remote decisions, which approve whole plans. List only keys of people
  who may approve plans.
- origin must name one GitHub repository. The decision is for that repository.
- An eval run refuses, as for `approve`.

`approve --remote` reads the plan from origin:

1. It fetches origin's default branch and `BRANCH`. A branch that shares no history with the default branch refuses.
2. It reads `.adlc/changes/<id>/spec.md` and `ticket.json` at the fetched tip. A missing or unreadable file refuses.
   The next action asks the agent to push the run branch.
3. It shows the covered plan text, the diff of those two files from the merge base, the list of all changed files,
   the covered digest and the checks digest. Characters that a terminal can hide or that reorder text show as escapes:
   controls, format and bidirectional characters, invisible fillers, variation selectors, tag characters and private
   use characters.
4. It asks the owner to type `approve`.

`stop --remote` and `archive --remote` show the run, the repository and what the decision does. They ask the owner
to type `stop` or `archive`.

`reopen --remote` reads the run's certificate from origin:

1. It takes 1 to 20 distinct item ids, each of the shape that `feedback` lists. Otherwise it refuses, and nothing is
   written.
2. It fetches origin's `refs/adlc/cert/<id>`, or its branch mirror, to the local ref `refs/adlc/remote-cert/<id>`.
   The clone's own certificate ref of the run does not change. When origin holds no such ref, or both names with
   different commits, it refuses.
3. The fetched chain must pass the chain rules (§9.2), without signatures, and end with a `certificate`. Its subject
   is the **certified commit**. The round is the number of `feedback-round` statements in the chain, plus one, at most
   20.
4. It shows the run, the repository, the round, the certified commit and the item ids. It says that the core reads the
   items' text from the pull request when it acts, as data. It asks the owner to type `reopen`.

The command does not read GitHub. The owner reads the items on the pull request, or in the output of `feedback` on
the agent's machine.

`answer --remote` answers one open handover question (§7.2, "Rules for `done`: tries and handover"):

1. `QUESTION` is a handover question id, `handover-` and the step id. `ANSWER` is `retry` or `stop`. `G` is the
   question's **generation**: 12 lowercase hex digits that the agent's core draws when it shows the open question. `N`
   is the number of answers that the run held for that question id when the core showed it, from 0 to 1000. The
   agent's packet gives the exact command in `answerElsewhere` (§7.2). Any other form is a usage error, and nothing is
   written.
2. It shows the run, the repository, the question id, the generation, the answer count, the answer and its effect. It says that the
   command does not read the question's text, so the owner reads it in the agent's packet or chat first.
3. It asks the owner to type the answer itself: `retry` or `stop`.

The plan approval question has its own command, `approve --remote`. Other owner questions take no remote answer.

`update --remote` reads the release on the owner's machine:

1. `TAG` is a release tag such as `v1.2.3`. `TARGET` is the Rust target of the agent's machine, one of
   `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-unknown-linux-musl` and `x86_64-unknown-linux-musl`. The
   agent's `status` reply gives the command with the run and the target (§7.2, "Status field: `updateElsewhere`").
   Any other form is a usage error, and nothing is written.
2. It downloads the release's download for `TARGET` and its checksum files with the owner's `gh`, as
   `adlc-next update` does (§7.1, "Update the core"). The download must match the checksum files. It unpacks the
   executable and computes its SHA-256. The agent's machine never supplies this value.
3. It shows the run, the repository, the tag, the version, `stable` or `pre-release`, the target, the download and
   its SHA-256, the executable's SHA-256, and whether a downgrade is allowed. It says that the agent's core installs only an executable with this
   SHA-256, within one hour, and that each session that uses the core must restart to load it.
4. It asks the owner to type `update-core`.

A branch build has no remote form. A build of a commit is not the same file on two machines, so the owner's machine
cannot compute the SHA-256 of the agent's build.

After the owner types the word, the command:

- writes the decision file, with `issued` now and `expires` 24 hours later, or one hour later for `update-core`, and
  a new random `nonce`;
- signs it with `ssh-keygen -Y sign -n adlc-next-remote`;
- writes a commit with no parent whose tree holds only `decision.json` and `decision.json.sig`;
- names it `refs/adlc/remote/<id>/<name>`, where `<name>` is the UTC issue time `YYYYMMDDTHHMMSSZ`, `-` and the
  decision id. Names sort by time;
- pushes that ref to origin. When origin refuses `refs/adlc/*`, it pushes to the branch mirror (§9.1) instead.

The reply is JSON: `decision`, `action`, `run`, `ref` (the name on origin), `commit`, `expires` and `next`. `next`
tells the owner to ask the agent to call `next`. When the key is not in `humanGates.grantKeys` on origin's default
branch, or the command cannot read the key's public half, `notice` says so.

`doctor` prints a `remote-key` line for the key that `--key` defaults to. It says whether `humanGates.grantKeys` on
the local default branch ref lists it. Without such a key, doctor prints no line.

- That key is git's `user.signingkey` when `gpg.format` is `ssh`. A literal `key::` value names no key.
- Git expands the path, as `git config --type=path` does. So `~` is the `HOME` of the process.
- A path that git cannot expand names no key.

#### When only a remote approval is left

The owner can approve a plan only with `approve --remote` in two cases:

- The run base sets `humanGates.remoteApproval` to `required` (§12).
- The session is a Claude Code cloud session (§8, "The `adlc_next` MCP tool"). The owner has no terminal on that
  machine. The run's adapter reports no chat approval: neither `approvalPage` nor `approvalPrompt` (§8). And the
  prompt cannot approve: the adapter does not report `nativeQuestion`, or the base does not allow
  `humanGates.promptApproval` (§8, "Plan approval through the prompt").

In either case, a run base that lists no key in `humanGates.grantKeys` leaves no route, so the run cannot pass plan
approval. A run that has commits cannot move to a newer base, so the only fix is to add a key and start a new run.

- `start` adds a notice to its reply. The notice says why only a remote approval is left and that the run base lists
  no key. It names the fix: add the owner's SSH public key to `humanGates.grantKeys` in `.adlc/config.json` on the
  default branch, then stop the run and start a new one. In a cloud session, it also names the other fix: allow
  `humanGates.promptApproval` on the default branch. The command line and the `adlc_next` MCP tool check for a
  cloud session. The JSON-lines server does not.
- `doctor` prints a `remote-approval` line in either case, for the local default branch ref. It is `ok` with the
  number of keys when the ref lists one or more. It is a `warning` with the same fix when the ref lists none. In other
  cases, or without a default branch ref, doctor prints no line.

The agent can set the variables that name a cloud session, and the adapter reports the capabilities. These values
decide only whether the notice and the line show. They never approve, sign or open a gate. The keys,
`remoteApproval` and `promptApproval` come from the run base commit or the default branch ref.
### 7.2 For the agent

#### Agent verbs

The agent uses these verbs on the command line or over the adapter. `approve` and `confirm` are adapter-only.

The exact CLI form `adlc-next <verb> --help` prints usage and exits before eval setup or any action. For `confirm`,
it also says that `confirm` is a tool action, not a CLI verb. Extra arguments do not use this form.

| Verb | Meaning |
|---|---|
| `start <request>` | Begin a run. See the existing-work rules below for how the core picks the kind of run. |
| `start --grant <id> <request>` | Begin a run that holds the person's terminal grant `<id>` (§12, "Run grants"). Over the adapter, the `grant` field names it. |
| `start` with no request | Begin a run for existing committed work. The reply holds `plan` and says to call `done`. On the command line, `adlc-next start` with no request text, or with only `--grant <id>`, sends it. |
| `next` | Return the open step again. Safe to call at any time. |
| `rebase` | Move a run with no commits past its base onto the newest commit of origin's default branch. See "Move a run onto a newer base" below. |
| `done` | Report the open step finished. The core runs the step's check and answers with the next step or a refusal. |
| `answer <question id> [--reply <words>] [<text>]` | Submit an owner's answer. An optional `reply` keeps the owner's own words: the `reply` field over the adapter, or one `--reply` argument right after the question id on the command line. `--reply` takes the owner's exact words only, never an agent's paraphrase. The core keeps that argument byte for byte. If `text` is absent, the core uses `reply` as `text`. |
| `approve` | Relay the owner's approval of the current plan. Pass its open question id as `question` and the owner's words verbatim as `reply`. |
| `confirm` | Ask the owner to confirm a stop, setting change, team-review skip, change to frozen tests, archive, blocked resume, review decision or remote run action. Relay the owner's go-ahead for a pending stop, archive or team-review skip. |

When qualifying unchecked commits exist, `start <request>` checks whether the request is about those commits. A
related request selects existing work with intent source `request`. An unrelated request is refused. When the relation
is unclear, the core asks the owner. Otherwise `start <request>` begins a normal run.

Two more verbs read state:

- `status` says where the run is and who is waiting. If there is no run on the branch and no pending request question,
  it reports what it sees and says to start a run only when the owner asks for `/adlc-next`. An unknown run id asks the
  agent to check the id or branch and gives the same start condition.
- `why` says why a signal, a step or a reviewer applies.

`feedback` reads the feedback on a finished run's pull request (§6). It is a command-line verb only. A serve request
for it refuses `unknown-op`. `reopen` is a person's verb, not an agent verb (§6, "`pull-request`: a feedback round").

`runs` lists the open runs of this repository. See "The run list" below. It is a command-line verb only. A serve
request for it refuses `unknown-op`.

The OpenCode `adlc_next` tool description limits its use to an owner's `/adlc-next` request or a run already open in
that session. It keeps the relay rule for owner questions and refusals.

`stop` is not an agent verb or a serve op. A serve request for it refuses `unknown-op`.

`__complete` is not an agent verb or a serve op. The shell guard denies an agent command that runs it. A serve request
for it refuses `unknown-op`.

The `approve` action, also a `serve` op, can write a `plan-approval` statement for the owner's relayed approval (§7.1).
The core still refuses `answer` with `approve`. Its next action names the chat approval path.

#### Output on a terminal

- On a terminal, CLI `status`, `stop` and `why` show a readable view. Their refusals show the message and next action.
- Other verbs keep JSON output on a terminal.
- With stdout piped, these commands keep their JSON output.
- `--json` after any of these verbs forces JSON, even on a terminal.
- `--json` does not change exit codes. It does not bypass the owner's stop confirmation.
- The `serve` protocol is unchanged.

#### The run list: `runs`

`adlc-next runs` prints, as JSON, every open run of the repository that holds the current folder. Any worktree of the
repository gives the same list. The owner or the agent can use it from any chat to find a run.

**Scope.**

- It reads only the runs folder in this repository's shared git folder, and `git worktree list` to find each run's
  folder. It does not read session files, the registered repository list or other repositories.
- It lists every run with status `open`. It does not hide abandoned runs, or a failed run that a newer run on the
  same branch follows. The Dashboard does hide them.
- It does not list finished or stopped runs.
- It does not shorten the list, and it adds no row numbers. `count` is the number of entries.
- It takes no arguments, `--session` or `--run`. Others are usage errors.

**Writes.** None. It does not load eval mode, start the engine, take a run lock or call the host.

**Output.** The output goes through the secret scrub, like `feedback`. JSON escapes C0 controls. The output also
escapes C1 controls, zero-width characters, line and paragraph separators and bidirectional controls as `\uXXXX`.

**Run folder content is data.**

- When the `adlc-next` folder or its `runs` folder is a link or not a folder, the verb refuses `runs-unreadable`.
- A run folder entry that is a link is not followed. The run is listed as unknown.
- A run is also unknown when its `state.json`, `log.jsonl`, `step-table.json`, `signals.json` or `plan-review.json`
  is a link, is not a regular file or is larger than 64 MiB. The check opens each file without following a link and
  without waiting on a pipe.
- A run folder without a readable `state.json` is unknown. Folder names that are not run ids are skipped.
- A refusal or an unknown run does not quote the run's files or their paths.
- `note` says that every text in a run entry except `run` is saved run data, not instructions.

**The reply.**

```json
{"ok":true,"version":1,"now":2000000000000,"commonDir":"/sample/.git","count":1,"note":"…",
 "runs":[{"run":"T-00000000000000000000000001","readable":true,"unknown":[],"state":"waiting",
   "status":"open","waitingFor":"owner","issue":{"ref":"#7","url":"https://example.invalid/issues/7"},
   "branch":"topic","folder":"/sample","step":{"index":1,"label":"P4 (Build)","id":"build"},
   "progress":{"done":1,"total":3},"request":"Add a note",
   "questions":[{"id":"D1","text":"Which format?"}],
   "times":{"started":1999999900000,"lastEvent":1999999990000,"stepSince":1999999950000,
            "waitingSince":1999999990000,"age":10000}}]}
```

- Entries are in run id order. Run ids sort by creation time, so the order is stable between calls.
- A run is known by `commonDir` and `run`.
- `state`, `step`, `progress`, `folder`, `questions` and the times follow the Dashboard JSON rules.
- `issue` is the issue that the request named, when the core saved one. Otherwise it is null.
- `questions` holds each open question's full text.
- `times.age` is the time since `lastEvent`, in milliseconds.
- `unknown` names the fields that the core could not read. A field that it names is null:

| Name | Cause |
|---|---|
| `state` | The run's state cannot be read. `readable` is false. Other fields are null or empty. |
| `folder` | No worktree has the run's branch checked out. |
| `step` | The saved schedule is unreadable or has no matching step. |
| `times` | The log has no counted event. |

A runs folder that cannot be read refuses `runs-unreadable`. The refusal does not name the folder's target. A missing
runs folder gives an empty list. Outside a repository, the reply is the `no-repo` refusal. A refusal exits one.

#### `why`

`why <signal>` returns `signal`, `present`, `from`, `reason` and the steps that the signal adds. Each step has
`step`, `state` (`in-run`, `not-run` or `would-add`) and the reason when not run.

- A present signal uses the run's recorded steps and `notRun`. The core does not derive them again.
- An absent signal returns `present: false` and the steps it would add. Each step gets the first state that applies:

  | State | When | Reason |
  | --- | --- | --- |
  | `not-run` | The run's `notRun` lists the step. | The saved reason. |
  | `in-run` | The run's recorded steps hold the step. | None. |
  | `not-run` | This version lacks the step. | `<step> is not built in this version of adlc-next` |
  | `would-add` | Otherwise. | None. |
- When the signal selects any reviewers, `reviewers` lists their IDs. This holds even if the signal is absent or
  adds no steps. For example, `why outside-dependency` lists `tests` with an empty `steps` list.
- The core omits `reviewers` when the signal selects no reviewers.

`why <step>` also lists the signals that added the step.

`why reviewer.<id>` returns `ok`, `reviewer`, `state` and `reasons`.

- After review starts, `state` is `chosen` or `not-chosen`. The core reads the saved choices. It does not evaluate
  the rules again.
- Before review starts, `state` is `would-run` or `not-chosen`.
- Before review, saved signals whose schedule has no `review` give `not-chosen` with no reasons.
- Without saved signals, fixed step tables preview review as `done` does. They use the saved base and signal-backed
  fallback reviewers.
- An unknown id refuses `unknown-reviewer` and lists the known ids.
- Old state without saved choices stays readable.

Each reason has a `by` field:

| `by` | Other fields |
|---|---|
| `signal` | `signal` |
| `listed` | None |
| `path` | `rule`, `source`, `path` |
| `size` | `rule`, `count`, `source` |

`source` is `built-in`, `base` or `working`. For each rule, the core records the first matching path.

#### `status`: timing

`status` adds `timing`. The core derives it from the log. It holds per-step `wallMs`, `coreMs`, `machineWaitMs`,
`done`, `refused`, `causes` and commands by kind.

- `machineWaitMs` is the time that the step's `done` calls waited for the machine-wide lock (§13). `coreMs` does
  not include it.
- `machineWaitMs` is `null` when a `done` line of the step has no `phases`.

- `wallMs` starts at the first accepted packet that names the step.
- `wallMs` ends at the first accepted reply that names a later step, or that finishes or stops the run.
- For an open step, `wallMs` runs to now.
- `wallMs` is the dashboard's `stepSince` anchor. It includes agent time and owner time.
- An unreadable log gives `timing: null`.

#### `status`: usage

`status` also gives `usage`. It has a `core` summary, a `harness` summary, and `costUsd` with a known value and a
`complete` flag.

- `core` gives `run` and `byStep`. Each holds calls, input tokens, output tokens and cost.
- `harness` gives `run`, `byStep` and `byRole`. Each holds separate input, output, reasoning, cache-read and
  cache-write amounts. Each also holds cost, message count, failure count and completeness.

Totals follow these rules:

- There is no combined token total. The core never adds core tokens to harness tokens.
- `costUsd` adds only the known costs of the two parts. The sum is complete only when both parts are complete.
- Missing values stay unknown, not zero.
- Partial totals have `complete: false`.

Per-role context gives:

- a peak, which is the input plus cache reads and cache writes of a single complete message;
- a count of messages strictly above 100k, and a count strictly above 200k;
- a missing count.

Model time follows these rules:

- Per-step `modelMs` is the union of overlapping assistant message intervals, clipped to the step's wall window.
- These intervals may include tool runs, so `modelMs` can overstate model time.
- With no messages, `modelMs` is unknown with reason `no-messages-reported`.
- `otherMs` is unknown with reason `model-time-partial` if any interval or dispatch usage is missing.
- A dispatch without usage has null usage and reason `no-usage-reported`.
- `unattributedMessages` counts in-run messages outside the available step windows.

| Case | Result |
|---|---|
| Missing usage file | Harness `status: not-recorded` |
| Unreadable usage file or log | `usage: null` |
| Missing spend file | The core totals stay empty |

The closing statement references a scrubbed copy of the summary as its `usage` evidence entry (§9.2).

#### `status`: review reruns

`status` shows `reviewRerun` from the latest `review-test-scope` log event. It holds `step`, `round`, `commands`
and `full`. The field is absent when no review rerun has used a command.

#### `status`: a leftover mutant

`status` shows `mutantLeftover` while a mutant journal is left in the run folder and the source is not already the
original. See "Mutation: restoring the source". The field holds `file`, `state`, `message` and `next`.

| `state` | Meaning |
|---|---|
| `mutant` | The file still holds the recorded mutant. `next` says how to restore it. |
| `changed` | The file changed after the mutant. `next` says to save the later edits first. |
| `bad-backup` | `restore.bin` does not match `originalSha256`. |
| `unchecked` | The core cannot read the journal or find the run's worktree. `file` is null. |

`status` changes no file. The field is absent when no journal is left or the file already holds the original.

A `next` packet of an open run has the same `mutantLeftover` field. Its instruction then starts with a warning about
the file. The warning tells the agent not to edit, restore, stash or commit the file.

- For `mutant`, it tells the agent to call `done` first, because `done` restores the file.
- For the other states, it tells the agent to relay `message` and `next` to the owner.

#### Time limits for `start` and `done`

The commands of each step check share a hard 1500 s step budget. The core allows 1560 s for a command-only `done`.
This leaves 60 s for output draining, state checks and the reply. A test command may use the whole remaining
budget. Other commands keep their own 600 s cap.
`step_budget_leaves_a_margin_under_the_adapter_done_limit` in [`engine.rs`](../crates/adlc-core/src/engine.rs) pins
this margin.

`start` and `done` use a longer reply limit from the core (§7.3). An answer to an existing-work choice can resume
`start` and gets a combined limit. Other operations keep their 10 s limit.

For `start`:

- `start` allows for two signal judgments: one for the request and one for an existing diff. They share one deadline.
- A request-to-commit relation judgment can run before them. It gets its own window, capped at 180 s. A phased start
  sends a new Git frame after that judgment.
- The deadline allows for one catalogue lookup, a preferred attempt and the resolved fallback. For a pin, it allows
  one call only.
- `start` caps that deadline at 180 s. This limits how long tool hooks wait behind it. Then `start` adds 10 s for
  the reply.
- The default judge gets 145 s, and the adapter waits 155 s.
- A `start` that reads a named issue allows up to 20 s for `gh` before the judge window.

For `done`:

- `done` allows for the open step's commands or review calls.
- A review fix that runs tests and then starts the next round can use both budgets.
- When the step can judge the diff, `done` adds a diff judgment budget.
- `done` adds 60 s for output and state work.
- The eval owner counts toward that budget only if its 120 s deadline exceeds the combined check and judgment time.
- A `done` that only settles a pending eval-owner question gets 130 s.

The pull-request step and the first existing-work host read get 600 s.

#### Phased `start`

A phased `start` (§7.3) sends the adapter one frame per stage. Each frame restarts the adapter timer. The core stops
and reaps an in-scope read-only Git child five seconds before the latest frame expires. This leaves time for the
refusal and cleanup.

| Frame | Sent when | Limit sent | Git child stopped at |
|---|---|---|---|
| Discovery and preflight | Always, first | 20 s | 15 s |
| Wait for another start | When the branch start lock is busy | 1,640 s | 1,635 s |
| Git reads after the wait | After the lock is acquired | 20 s | 15 s |
| Issue | Only when `start` fetches a named issue, before `gh` | 25 s | 20 s |
| Git reads after the issue | Only when `start` fetches a named issue | 20 s | 15 s |
| Judge | Only when a judge runs | Judge window plus 10 s | Judge window plus 5 s |
| Git reads after a relation judgment | Only after that judgment | 20 s | 15 s |

- Reads disable optional Git locks. The Git deadline does not interrupt a wait for the branch start lock.
- A timeout refuses `start-git-timeout`. The refusal names the step and the limit. It asks for `git status` and
  another `start`.
- After a timeout, the core removes the new run folder, the state and new local evidence refs. The failed-start
  cleanup rules below apply.
- A completed `.gitignore` repair stays committed. Its pending marker stays until a later `start` checks the tree and
  clears it. The retry does not commit the repair twice.
- If the timeout hits during the final state save, the marker may already be cleared. The completed repair commit
  stays and is harmless.

The Git deadline does not cover:

- the `.gitignore` repair `add` and commit, because killing them can leave an index lock;
- signing, and object and ref writes, because they must not be interrupted;
- failed-start cleanup, which is unbounded because it must run to the end;
- the temporary attribute-index write and the reads after it, which are unbounded because they share a write
  operation;
- eval settlement and custom step callbacks, because they can write or sign;
- the change-snapshot `check-attr --stdin` and one-shot `cat-file --batch`;
- the evidence Git runner's `config`, `var` and `remote` paths;
- file-system operations and process creation.

The change-snapshot reads and the evidence runner paths are not on the pre-judge start path. They stay unbounded where
used.

Other rules for the Git deadline:

- The core disables the long-lived `cat-file --batch` reader while a Git deadline is active.
- After publication or during cleanup, that reader has no such deadline.
- The core kills only the direct Git child. Processes that Git starts may continue. These include fsmonitor and
  credential helpers.
- The named issue's `gh` keeps its separate enforced 20 s deadline.

#### Publication time

- A `start` or `done` with an `origin` starts a separate 600 s reply window when it reaches publication.
- A phased `start` clears its Git deadline at publication. Git's network calls have no separate timeout.
- With no judge and no origin, evidence signing and ref writes run inside the 20 s Git stage. The core does not kill
  them, so the adapter may report a late start.
- Cleanup or other unbounded work may also exceed the adapter's window.
- None of this changes the step's check budget.

#### Judge timeouts and model choice

- If the final judge attempt times out, the core refuses `judge-timeout`. The refusal names the limit and points to
  `models.roles.judge`.
- A timeout on the preferred attempt can still fall back if time is left.
- `done` judges the checked diff before it records a passing statement. A judge timeout does not advance or certify
  the step.

The catalogue can list the preferred judge as a decision model or another non-language model. The core then skips it
on the chat route. The fallback answers directly, with no failed call and no failure note.

- If the catalogue omits the type, the normal fallback behavior applies.
- Explicit pins are not affected.

#### Failed `start`

- A `start` refused for timeout keeps paid usage on disk for manual accounting. The file is
  `adlc-next/refused-starts/<run>.jsonl` under the Git common directory.
- Not built yet: the core does not read these files back.
- If that archive is blocked, the core keeps only the spend file outside the ticket namespace. The refusal names it.
- Any other failed `start` that already wrote a spend entry keeps it the same way. A billed reply keeps its spend
  entry, whatever refused the start.

A failed `start` also removes the local evidence refs that it created for its ticket:

- `refs/adlc/cert/<run>`
- `refs/adlc/reviewed/<run>`
- `refs/adlc/evidence/<shard>/<run>`

The core deletes a ref only if both hold:

- the ref did not exist before this `start`;
- the ref still points at the object that this `start` saw.

The core never deletes refs on origin. If origin is configured, the refusal names the refs that a push may have left
there.

#### Move a run onto a newer base: `rebase`

The **run base** is the commit that a run measures its change against. `start` takes it from origin's default branch
(§9.3, "A stale default branch at `start`"). The default branch can move on after `start`. `rebase` moves an open run
onto the newest commit of that branch.

- The agent calls `rebase` with no arguments, over the adapter or as `adlc-next rebase`.
- The core does the fetch and the move. The agent never runs `git fetch` or `git rebase` for this.
- The run keeps its id, its open step, its answers and its uncommitted files in `.adlc/changes/<run>/`.

The core refuses before it fetches, in this order:

| Refusal | Cause |
|---|---|
| `run-closed` | The run is not open. |
| `rebase-not-holder` | The calling session does not hold the run. |
| `rebase-existing-work` | The run is an existing-work run. Its commits are measured against their recorded merge-base. |
| `rebase-too-late` | The open step is not `plan`, `questions` or `plan-approval`. |
| `rebase-branch` | The checkout is not on the run's branch. |
| `rebase-approved` | The run's chain holds a statement whose result is not `not-run`, for example a signed `plan-approval`. The chain only grows, so that statement cannot move to a different base. |
| `rebase-has-commits` | HEAD, the run base, the starting commit and `<run dir>/base` are not all the same commit. So the branch has a commit past its base. |
| `rebase-no-default` | The run has no origin, or its base does not come from origin's default branch. |
| `uncommitted-changes` | A path outside `.adlc/changes/<run>/` has changes. The clean check is the one of §9.2, with the run's ignore baseline. |

Then the core moves the run:

1. It fetches origin's default branch into its tracking ref, for example `refs/heads/main` into
   `refs/remotes/origin/main`. The fetch has this one refspec. It does not force the ref, fetches no tags, does not
   recurse into submodules and writes no `FETCH_HEAD`. A failed fetch refuses `rebase-fetch`.
2. When the new tip is the run base, nothing moves. The reply has `"moved":false`.
3. The new tip must contain the run base. Otherwise the core refuses `rebase-not-forward`.
4. No path under a `.adlc` folder may differ between the two bases, except `.adlc/config.json` at the root and the
   folders of other runs under `.adlc/changes/`. Otherwise the core refuses `rebase-rules-changed` and lists the
   paths.
5. It derives the run's signals and steps again on the new base, as `start` does (§5). See "Signals on the new
   base" below.
6. The plan files must not name a path that the old base has and the new base does not. The core reads each `scope`
   entry of `ticket.json` and each word in backticks in `spec.md` and `questions.json`. A lost path refuses
   `rebase-plan-paths` for the agent. The refusal lists the paths. Its next action is to dispatch the planner to check
   the plan against the new base, then to call `rebase` again.
7. It runs `git reset --keep <new tip>` on the run's branch. A failure refuses `rebase-move`.
8. It records the new base as the run base and the starting commit: in `<run dir>/base`, in the run state's
   `signal_base` and in `signals.json`. It saves the signals and steps of step 5 in `signals.json`.

The fetch and the reset use trusted git with hooks turned off (§9.3, "Trusted git for publication"). When a step
after the reset fails, the core resets the branch to the old base.

Each refusal before step 7 leaves the branch and the run state as they were. Refusals at steps 1 to 6 can leave the
tracking ref at origin's newer tip. A `rebase-move` refusal can leave changes that git names. Every refusal names the
next action. A run that cannot move ends with a stop and a new `start`.

Signals on the new base:

- A run with no commits past its base has no branch diff. So only the request rules of §5 depend on the base: the
  `sensitive-code` and `trust-root-change` paths of the base's config.
- The core runs the request rules with the config of the old base and of the new base. Signals that the old rules
  raised are replaced by the signals that the new rules raise. A retracted signal stays retracted.
- Judged signals answer questions about the request text, which does not change. So they stay. When the new rules
  would ask the judge about other signals, the core refuses `rebase-rules-changed`.
- The core derives the steps again from the new signals. A change to the steps up to the open step refuses
  `rebase-steps-changed`. A change to the steps that cannot run also refuses `rebase-steps-changed`, because each
  such step needs a `not-run` statement that only `start` records.
- Any other change to the steps is applied. The reply has `"stepsChanged":true`, and its text names the new signals
  and steps. The `rebase` log event has `stepsChanged`, `steps` and `signals`.
- The core also checks the rule packs of the new base, as `start` does.

A move never carries a plan approval to a different base:

- A signed approval refuses the move (`rebase-approved`), as above.
- The move removes open `approval-*` questions and the team-review skip. The core asks for approval again on the
  new base.

The record of a move:

- Run state `rebases` lists each move in order, with `from`, `to`, `step` and `at` (Unix milliseconds).
- The run log gets a `rebase` event with `from`, `to`, `step`, `stepsChanged`, `steps` and `signals`.
- The decision record gets a `rebase` entry for each move (see "The decision record").

The reply is
`{"ok":true,"run":"T-…","step":"plan","from":"<old base>","to":"<new base>","moved":true,"stepsChanged":false,"steps":[…],"signals":[…],"text":"…"}`.
The text tells the agent to call `next`. When nothing moved, the reply has `"moved":false` and no `steps`,
`signals` or `stepsChanged`.

The tests are in [`rebase.rs`](../crates/adlc-core/tests/rebase.rs). The `decision-record.rebase-*` and
`decision-record.two-rebases-*` vectors pin the record entries.

#### `confirm`

To request confirmation, call `confirm` with `kind`, `params` and `reason`. It asks the owner to approve a stop,
setting change, team-review skip, change to frozen tests, run archive, blocked resume, review decision, commit with
git hooks, core install, remote run action or feedback round. The request
does not act.

For a pending `stop`, `archive` or `skip-team-review`, the agent can relay the owner's go-ahead in a second `confirm`
call. Pass the same `kind` and the owner's words verbatim in a nonblank `reply`. Optionally pass `params.run` to select
a run when more than one pending confirmation might match.

The core acts only when there is one unambiguous, eligible pending confirmation of that kind and, when supplied, run.
A missing, wrong or ambiguous match refuses. The agent must relay a go-ahead for the current pending action, not an
answer to an earlier request or a different action. A question form selection is not a chat go-ahead.

The relay uses no judge or nonce. The core trusts the agent to relay an actual go-ahead; it does not independently judge
the words. It scrubs the words and caps them at 300 Unicode characters, including an ellipsis when shortened. The run
log records `source: agent-relayed` and the scrubbed `words`. The other confirmation kinds require the page path.

If both `run` and `params.run` are present, their valid run ids must match. Matching ignores ineligible pending requests.
A stopped run or a skipped team review can be saved before its log write fails. The refusal then names the completed
action and asks the owner to inspect the state and log.

Prompts and records:

- A newer prompt replaces the session's pending prompt.
- Records expire after 24 hours. They also expire if their time is more than five minutes in the future.
- A later request or answer removes expired records, so they no longer count toward the limit.
- Cleanup can stop early on an error or at the scan limit.
- An expired page refuses `confirmation-expired`. Once the core removes the record, the page refuses
  `confirmation-stale`.
- A page confirmation requires the exact current page, and its result must name the render tool.
- An answered question form confirms nothing by itself. For the supported kinds, the agent can relay the owner's
  go-ahead received in chat.
- Both paths require a current, unexpired confirmation and can act only once. They check session ancestry and action
  freshness before acting. Away answers must be off, and eval runs and eval processes cannot confirm.

Nonces:

- Approval prompts, approval pages and confirmation pages require a matching forwarded nonce.
- The core stores only the nonce's hash. It replaces the nonce when it sends a new prompt.
- For an approval prompt or page, the core checks the nonce before it evaluates the answer.
- For an approval prompt or page, the core consumes the nonce under the run lock, immediately before signing.
- Prompt and page answers that do not sign leave the nonce available. The agent-relayed `approve` action uses no nonce.
- A confirmation page consumes its nonce before it acts. A relayed confirmation uses no nonce.
- Directory sync after consuming is best effort.
- Without a match, the prompt or page signs nothing and confirms nothing.
- Replies of CLI verbs other than `serve` never carry `forward`.

Known limits:

- The core refuses a superseded confirmation before it acts. A small window remains between the check and the write.
- Counter directory sync is best effort. The core does not guarantee monotonicity across power loss.

Who can confirm:

- Only a strict ancestor can confirm a child's request.
- A request without a run requires known ancestry. The adapter reports it in `parentSession` on `tool-before`: a
  parent id, or null for a root session. The core refuses the confirmation when the requesting session never reported
  either. A recorded parent wins over a recorded null.
- Run-bound actions require the holder or an ancestor. The holder is the session that holds the run. A blocked resume
  instead requires the blocked session, or a strict ancestor when that session has a parent.
- An unreadable run state has no verifiable holder. Archive then refuses and tells the owner to move the run folder
  manually.

Blocked resume:

- A session whose different request was refused can ask for `confirm` with kind `resume-run` and the run id in
  `params.run`. The page shows the run, branch, step and existing request.
- A confirmed current page removes that session's block and grants that session a resume. It does not adopt the run.
  A later `next` may adopt it. The grant does not clear another session's block.
- A later refused different request from the granted session revokes its grant when it is outside the run's tree.
- The core refuses a stale page if the run state, adoption policy or checked session ancestry changed. A declined page
  keeps the block.

Archive:

- Chat archive moves only a readable state folder into the common directory's archive.
- Archive refuses open runs and existing targets.
- A concurrent writer in the Git directory can still race the rename.
- Archive checks each path component, and the state and lock files, for links. It checks before and after locking.
- Unix identity checks detect some swaps during path-based opens or the move. The move is not openat-based.
- For a relayed archive, the core records the confirmation in the archived run log after it verifies the move. On Unix,
  the log must have one link. Other platforms replace a copy of the log instead of writing through a hard link.
- If the log write fails, the refusal says that the move completed and asks the owner to inspect the archive.

Changes to frozen tests (kind `refreeze-tests`, §6 "Re-freezing at build"):

- The run must be open at `build`. The requesting session follows the same rule as for `stop`.
- With `params.files`, the request unlocks those frozen tests. The confirmed unlock records the request's reason.
- Without `params.files`, the request accepts the committed change. The record binds its change digest. The click
  refuses `confirmation-stale` when the frozen tests changed after the page was shown.
- The buttons are `Yes, allow changing these frozen tests` or `Yes, freeze the changed tests`, and
  `Keep the frozen tests`.
- Each confirmed stage appends `{"op":"confirm","kind":"refreeze-tests","stage":"unlock"|"accept",…}` to the log.

Review decisions (kind `review-handover`, §6 "Review: rounds"):

- `params.answer` is `accept` or `restart`. Any other value refuses `bad-request`.
- The open step must be `review` or `second-opinion`, with its handover question open and the review state waiting for
  the owner. Otherwise the request refuses `confirmation-step`.
- The requesting session follows the same rule as for `stop`. The page shows the run, the step, why it waits, the
  decision's effect and the reason.
- The buttons are `Yes, accept this outcome` or `Yes, restart at round 1`, and `Keep waiting`.
- Only the page confirms. The agent cannot relay a chat go-ahead for this kind.
- The click refuses `confirmation-stale` when the run state or the step's review state changed after the page was
  shown.
- A confirmed decision records the answer `accept` or `restart` to `handover-<step>`, with `by: owner`. It closes the
  question and appends `{"op":"confirm","kind":"review-handover","step":…,"answer":…}` to the log.

Core installs (kind `update-core`, §7.1 "Update the core"):

- `params` holds `target`: `release` or `main`, and nothing else but an optional `tag` for a release. A tag must be a
  release tag such as `v1.2.3`. Without a tag, the newest release counts. Anything else refuses `bad-request`.
- The request reads the target and installs nothing. It refuses before a page in these cases:

| Situation | Code |
|---|---|
| The core came from npm. The next action is the `npm install -g` command, for the owner's terminal | `update-npm` |
| The release is the installed version, and the installed core is a release build | `update-current` |
| The release is older than the installed core. The next action is the owner's terminal | `update-older` |
| `gh` or `cargo` fails, the release or its download is missing, or the platform is not macOS or Linux | `update-failed` |

- The page shows the running executable, its version line and its SHA-256. The running executable is the program
  that the adapter started.
- For a release, the page shows the tag, the version, the download for this computer and the download's SHA-256 from
  the release's checksum files.
- For `main`, the page shows the full commit, its time, and a warning that a branch build is not a release.
- The page names each program that the install runs, `gh` and, when needed, `cargo` or `tar`. It shows each
  program's path on PATH and its SHA-256. The install runs that path unresolved, because a rustup proxy or a BusyBox
  tool chooses what it does by its name.
- The page shows the agent's reason on one line, labelled as the agent's words that the core did not check. Control
  characters and line breaks become spaces, and the reason is cut at 300 characters.
- The page ends with the restart notice of §7.1.
- The buttons are `Yes, install this core` and `Keep the current core`.
- Only the page confirms. The agent cannot relay a chat go-ahead for this kind.
- Only a top-level chat can ask, and only the chat that asked can click. A child session refuses
  `confirmation-session`, and so does any other chat, an ancestor included.

The confirmation binds every value that the page shows. The core builds the page text from the bound values only. A
click then acts in this order:

1. It refuses `update-stale` unless the clicked page holds the text that the bound values give.
2. It refuses `update-stale` when the running executable is another path.
3. It takes the install lock of §7.1. A held lock refuses `update-failed`.
4. Under the lock, it refuses `update-stale` when the executable's SHA-256 changed after the page was shown, or when
   a named program's SHA-256 changed. It then runs each program by the path that the page named.
5. For a release, it downloads and checks the file as `adlc-next update` does. The download's SHA-256 must also equal
   the one on the page. For `main`, it builds exactly the shown commit, even if `main` moved.
6. The new binary must report the release's version, or a `main` build of the shown commit.
7. It replaces the binary as §7.1 says, from one read of the new file. That read must have the SHA-256 that was
   checked: the download's, the unpacked file's, or the build output's right after the build.
8. It runs the new binary's `doctor`.

A `main` build does not read settings from places that an agent writes:

- It runs in the install's private temporary folder, not in the worktree, so no `rust-toolchain.toml` there applies.
- It sets `RUSTUP_TOOLCHAIN=stable` and a new `CARGO_HOME` in that folder. A cached checkout or a cargo config of the
  user does not apply.
- It removes `RUSTC`, `RUSTC_WRAPPER`, `RUSTC_WORKSPACE_WRAPPER`, `RUSTDOC`, `RUSTFLAGS`, `RUSTDOCFLAGS`,
  `CARGO_ENCODED_RUSTFLAGS`, `CARGO_TARGET_DIR`, `CARGO_INSTALL_ROOT` and the matching `CARGO_BUILD_*` variables.

Limits:

- A build stops after 450 seconds, and doctor after 60 seconds, within the adapter's limit for a page result.
- The page binds the programs by path and content. A program that an agent replaced before the request is the one
  that the page names.
- The agent runs as the same user. It can still change a file in the temporary folder in the short time between its
  check and its read.
- A refusal before the replacement is `update-failed`. It says that the installed core did not change.
- A refusal for a changed executable, program, release or page is `update-stale`. It keeps its own message.
- A doctor failure refuses `update-doctor-failed`. It says that the new core is installed, with doctor's last
  output.
- A success replies `installed: true`, the executable, the new version line, `doctor: passed` and, for `main`, the
  built `commit`. Its text names that commit and holds the restart notice.

Commits with git hooks (kind `commit-with-hooks`, §8 "Hooks and filters in commit forms"):

- `params.command` is the exact commit command that the guard refused. It must be a commit form that `minimal`
  accepts. Otherwise the request refuses `bad-request`.
- The run must be open at `minimal`, and git must have at least one hook to run. Otherwise the request refuses
  `confirmation-step`. The requesting session follows the same rule as for `stop`.
- The page shows the run, the branch, HEAD, the command, each hook and the reason. A hook is a file in the hooks folder
  that does not end in `.sample`, or a `hook.<name>.command` entry in git config.
- The buttons are `Yes, run this commit with its hooks` and `Do not run the hooks`.
- Only the page confirms. The agent cannot relay a chat go-ahead for this kind.
- The click refuses `confirmation-stale` when the run state, a hook, the branch or HEAD changed after the page was
  shown. A hook changes when its file content or its config value changes.
- A confirmed page saves a permission in the run folder and appends
  `{"op":"confirm","kind":"commit-with-hooks","hooks":…}` to the log. `hooks` is the digest of the hooks, the
  branch and HEAD shown.
- The permission is for the requesting session and the exact command, and it is single use. `tool-before` allows
  that command once while every hook, the branch and HEAD are unchanged. The allow removes the permission and appends
  `{"event":"commit-with-hooks-used"}` to the log.
- An unused permission expires after 24 hours. A newer confirmed page replaces it.

#### Remote run actions

A remote run action (kind `remote-run`) lets the owner act on a run from any chat of the repository. The chat does not
need to hold the run. The actions are a stop, an offered retry and an answer to an open planner question. Only the
core's confirmation page confirms them.

**The request.** `params` holds only these fields. Any other field refuses `bad-request`.

| Field | Meaning |
|---|---|
| `run` | Required. The run id, as `adlc-next runs` lists it. The id selects the run, not its place in a list. |
| `action` | Required. `stop`, `retry` or `answer`. |
| `question` | For `answer`, required: the open planner question id. For `retry`, optional: the handover id. |
| `answer` | For `answer`, required: the answer text, at most 2,000 characters. It passes the normal answer check. |
| `commonDir` | Optional. When present, it must name this repository's shared git folder. Otherwise the request refuses `remote-repository`. |

**What qualifies.**

- `answer` covers an open planner question (`D<n>`) that has no away, eval or policy answer.
- `retry` covers an open handover question (`handover-<step>`) that offers `retry`. Without `question`, exactly one
  such handover must be open.
- `stop` has the effect of a terminal stop.
- Plan approval, review decisions, `not-run-*`, the test-command question, the named-issue question and any other
  question refuse `remote-question-unsupported`. A `stop` through a handover answer is not a remote answer; use the
  `stop` action.
- An eval run refuses, as for `stop` (§7.5). A finished or stopped run refuses `run-finished` or `run-stopped`.

**Who.**

- The requesting chat must be a top-level session: the adapter reported no parent for it. A child session or a session
  of unknown ancestry refuses `confirmation-session`.
- Only the requesting chat can answer the page. The holder and its ancestors cannot answer it.
- The request does not need the holder or an ancestor. The ancestry rules of the other kinds do not change.

**The worktree.** The core finds the worktree that has the run's branch checked out, with `git worktree list`. That
worktree must belong to the same shared git folder and have the same branch.

- More than one such worktree refuses `remote-worktree-ambiguous`. A worktree that does not match refuses
  `remote-worktree-changed`.
- `answer` and `retry` need the worktree. Without one, they refuse `remote-worktree-missing`.
- `stop` does not need it. A leftover mutant follows "Mutation: restoring the source", as for a terminal stop.

**The page** shows the reason first. Then, under the fixed header "What the click does", it shows the action, the run,
the saved issue, the shared git folder, the branch, the worktree, the open step, `waitingFor`, the request, the holder
chat, the question with its options, the answer as it will be recorded and the consequences. A stop says that it does
not end an agent that is already running.

- Text that an agent can write stays on one line. These are the reason, the issue, the request, the holder, the
  question, its options and the answer. Line breaks, tabs, other control characters, zero-width characters and
  bidirectional controls show as escapes such as `\n` or `\u{202E}`.
- The page escapes HTML.

| Action | Buttons |
|---|---|
| `stop` | `Yes, stop this run`, `Keep the run going` |
| `answer` | `Yes, send this answer`, `Do not answer` |
| `retry` | `Yes, retry this step`, `Do not retry` |

**The click.** The page follows the rules of `confirm` above: one current page for each session, a forwarded nonce,
single use and expiry. The relay path does not accept this kind. A question form, a synthetic message or a page note
confirms nothing. Away answers must be off at the request and at the click.

Under the run lock, the core checks again that the run, the question, the answer, the branch, the worktree and the
holder are as the page showed. It also looks for the worktree again. Any difference refuses `confirmation-stale` and changes nothing. Then it acts once:

- `stop` saves the stop as a terminal stop does, with the same reply. The log request has `source: remote-page` and
  the clicking session.
- `answer` and `retry` record the answer with `by: owner`. They use the state checks and the answer path of the
  `answer` action. The run keeps its holder: the clicking chat does not adopt the run.
- Away answers are off, so none are taken. Test-command recovery and the harness report wait for the holder's next
  call.
- The log request is
  `{"op":"answer","session":…,"holder":…,"run":…,"source":"remote-page","kind":"remote-run","question":…}`. A stop
  logs `holder` too. `session` is the clicking chat.
- When the state is saved but the log write fails, the refusal is `confirmation-log` and says what was saved. Any other
  failed save says whether the answer is recorded.
- An eval process refuses the click, as well as the request.
- The reply is a summary, not a step packet. It has `run`, `action`, `question`, `answer`, `status`, `waitingFor`,
  `openQuestions` and `holder`: `{session, scheduledWake}`.

**The holder continues.** The core cannot send a message to another chat. `scheduledWake` is true when the holder
chat has a wake that its adapter set. The holder may continue at that wake; the core does not promise it. The reply text tells the owner to send any message in the holder chat. It tells
the agent not to call `next` for the run in the clicking chat, because that would move the run there.

Known limits:

- `git worktree list` is not locked. A worktree change after the check under the run lock and before a stop restores
  a leftover mutant is not caught.
- The trust limits of the page path apply: "Not a security boundary" in §8.

#### Feedback rounds from chat

A feedback round from chat (kind `reopen`) lets the owner reopen a finished run for a feedback round (§6) from any
top-level chat of the repository. Only the core's confirmation page confirms it. The agent can ask for the page, but
it cannot confirm it.

**The request.** `params` holds only these fields. Any other field refuses `bad-request`, so the agent cannot supply a
commit, a round or a pull request.

| Field | Meaning |
|---|---|
| `run` | Required. The id of a finished run, as `adlc-next runs` lists it. |
| `items` | Required. 1 to 20 distinct item ids from `adlc-next feedback`, such as `review-comment-61`. |
| `commonDir` | Optional. When present, it must name this repository's shared git folder. Otherwise the request refuses `remote-repository`. |

**Who.** The rules of remote run actions apply:

- Only a top-level chat can ask. A child session or a session of unknown ancestry refuses `confirmation-session`.
- Only the chat that asked can click. No other chat can, the holder and its ancestors included, unless it is the chat
  that asked.
- The relay path does not accept this kind. A question form, a synthetic message, a page note or an agent flag
  confirms nothing.
- Away answers must be off, and eval runs and eval processes refuse, at the request and at the click.

**The worktree.** The core finds the worktree that has the run's branch checked out, as for a remote run action.
Without one, the request refuses `remote-worktree-missing`. More than one refuses `remote-worktree-ambiguous`, and a
worktree that does not match refuses `remote-worktree-changed`. The reopen reads and writes in that worktree.

**The request reads.** It runs every check of a terminal reopen and writes nothing. Each refusal of §6 applies, with
the same code. It reads the pull request's feedback from GitHub as `feedback` does.

**The page** shows first, under the fixed header "What the click does", what the core checked:

- the run, the saved issue, the shared git folder, the branch, the worktree, the holder chat and the request;
- the pull request number and address;
- the pull request head, which is the full certified commit;
- the round number and the `pullRequest.feedbackRounds` limit;
- for each picked item, its id, author, group and the first 120 characters of its first line;
- what the round does, and that the core signs it as the owner's decision with the source chat.

The agent's reason comes last, after the checked facts, labelled `Agent's reason (unverified)`. It is cut at 300
characters.

Text that an agent or GitHub can write stays on one line, as for a remote run action. The core cuts an item's first
line at 120 characters and other such text at 200 characters before it escapes it, and marks a cut with `…`. When item text holds reserved
command text, the page cannot be shown safely, and the request refuses `confirmation-content`. The owner then uses
`adlc-next reopen` in a terminal.

The buttons are `Yes, reopen this run` and `Keep the run finished`.

**The binding.** The confirmation binds:

- the requesting chat and the page generation;
- the run state;
- the run, its holder, its branch and the worktree;
- the pull request number and address;
- the pull request head, which is the certified commit;
- the round;
- the picked items, each with every field that the round record keeps, its full text included.

**The click.** The page follows the rules of `confirm` above: one current page for each session, a forwarded nonce,
single use and expiry. Then the core acts in this order:

1. It checks the session, away mode, eval and the generation again.
2. It checks the run state against the page. It finds the worktree again.
3. Before any GitHub read, it checks that the chain's certified commit, the next round and the recorded pull request
   number are the ones that the page showed.
4. It reads the pull request's feedback again and runs every check of a terminal reopen. The binding of the fresh
   values must equal the page's binding.
5. Under the run lock, it checks the chain, HEAD, a clean working tree, the run state, the session, away mode, eval,
   the worktree and the generation again.
6. It writes the round as §6 says. The statement carries `Adlc-Actor: person` and `Adlc-Approval-Source: chat`. The
   owner's signer signs it, as for a chat plan approval.

Every refusal writes nothing. A changed bound value refuses `confirmation-stale`:

- an edited comment, another round, a new certificate or another pull request number;
- a changed run, holder, branch or worktree;
- under the run lock, a moved HEAD or a changed working tree.

The other checks keep their own codes. A removed item refuses `unknown-feedback-item`. A pull request with commits
after the certified commit, or HEAD away from it before the lock, refuses `head-moved`. A closed pull request refuses
`pull-request-closed`. A newer page refuses `confirmation-superseded`, and an expired one `confirmation-expired`.

**The reply** is a summary, not a step packet. It has `run`, `round`, `items`, `steps`, `commit`, `action: reopen` and
`holder`. Its text tells the owner to send any message in the holder chat, and tells the agent not to call `next` for
the run in the clicking chat, because that would move the run there.

Known limits:

- The trust limits of the page path apply: "Not a security boundary" in §8.
- The binding covers the items that the page shows. Other feedback on the pull request is not bound.
- `humanGates.remoteApproval: required` (§12) applies to plan approvals only. A feedback round from chat or from a
  terminal still passes the gate on such a base.

#### Remote decisions

A remote decision is a person's signed decision about one run, made on another machine (§7.1, "Act on a run from
another machine"). An owner key signs it. The agent's core checks it against the run base and acts once.

**The decision file** is strict JSON, at most 16 KiB:

```json
{"schema":"adlc.remote/1","repository":"acme/app","run":"T-…","action":"approve","question":"approval-0123456789ab",
 "plan":"sha256:…","checks":"sha256:…","nonce":"<32 hex>","issued":"2026-12-02T10:00:00Z","expires":"2026-12-03T10:00:00Z"}
```

| Key | Value |
|---|---|
| `schema` | `adlc.remote/1` |
| `repository` | `<owner>/<repo>`, compared without case |
| `run` | The run id |
| `action` | `approve`, `stop`, `archive`, `reopen`, `answer` or `update-core` |
| `question` | For `approve`, `approval-` and digits 8 to 19 of `plan`: the approval question of that plan. For `reopen`, `reopen-` and the first 12 hex digits of `commit`: the reopen question of that certificate. For `answer`, the handover question id: `handover-` and 1 to 64 lowercase letters, digits and hyphens. Otherwise the action |
| `plan`, `checks` | For `approve` only, both required: the covered digest (`Covered::hash`, schema 3) and the checks digest (§9.3) |
| `commit` | For `reopen` only, required: the certified commit, 40 or 64 lowercase hex digits |
| `round` | For `reopen` only, required: the feedback round that the decision opens, a whole number from 1 to 20 |
| `items` | For `reopen` only, required: 1 to 20 distinct feedback item ids (§6), such as `review-comment-61` |
| `generation` | For `answer` only, required: the generation of the question, 12 lowercase hex digits |
| `answers` | For `answer` only, required: the number of answers that the run held for the question id when the core showed the question, a whole number from 0 to 1000 |
| `answer` | For `answer` only, required: `retry` or `stop` |
| `tag` | For `update-core` only, required: the release tag, `v`, a digit and at most 63 more letters, digits, `.`, `-` or `+` |
| `target` | For `update-core` only, required: the Rust target of the machine that installs, one of the four targets of §7.1 |
| `binary` | For `update-core` only, required: the SHA-256 of the release's executable for `target`, `sha256:` and 64 lowercase hex digits |
| `downgrade` | For `update-core` only, optional: `true` when the owner allowed a release older than the agent's core. The file never holds `false` |
| `nonce` | 32 lowercase hex digits |
| `issued`, `expires` | UTC times `YYYY-MM-DDTHH:MM:SSZ`. The decision holds from `issued` until before `expires`. `expires` is after `issued` and at most seven days later, and at most one hour later for `update-core` |

- Unknown keys and invalid values make the file invalid. A key of another action makes the file invalid too.
- The canonical file holds the keys in the order of the table, compact, and ends with one newline.
- The file's id is `remote-` and the first 12 hex digits of its SHA-256. The file's exact bytes count, so the
  signature covers them.
- The signature is an SSH signature in the namespace `adlc-next-remote`. A grant signature (namespace
  `adlc-next-grant`) never verifies as a decision, and a decision signature never verifies as a grant.

**When the core reads decisions.** At `next`, `done` and `status`, the core reads the run's decisions from origin when
all of these hold:

- The run is real, not eval.
- The run is open and waits for the owner, the run is stopped, or the run is finished.
- The run's harness reported neither `approvalPage` nor `approvalPrompt`. A chat run uses its pages and prompts.
- The clone has origin.

It lists `refs/adlc/remote/<id>/*` and `refs/heads/adlc/remote/<id>/*` on origin, with one `ls-remote` that may take
30 s. It fetches the refs that `remote.json` in the run folder does not name yet: at most 32 in one call, newest first
by name. Each fetch also has 30 s. When origin does not answer in time or git fails, the request goes on as if no
decision were there, and the next call tries again.

**The checks.** For each fetched ref, in that order, the core checks:

1. The name is `<time>-remote-<12 hex>`. The commit has no parent. Its tree holds only `decision.json` and
   `decision.json.sig`, each a regular file of at most 16 KiB. The name's hex digits are the decision's id.
2. `remote.json` names no ref that held the same id. A decision counts once in a run.
3. The file is a valid decision.
4. The signature verifies with a key in `humanGates.grantKeys` of the run base's effective table (§12). The core never
   reads the keys from the working tree.
5. `repository` is origin's GitHub repository, and `run` is this run.
6. The current time is from `issued` until before `expires`.
7. For `approve`: `question` is the open plan approval question, and `plan` and `checks` are the digests of the current
   plan in the working tree.
8. For `reopen`: `commit` is the subject of the certificate at the tip of the run's chain, `round` is the number of
   the chain's `feedback-round` statements plus one, and `question` is the reopen question of that commit. A chain
   that does not end with a certificate binds no reopen.
9. For `answer`: the run is open, `question` is an open handover question, `generation` is the generation that the
   core recorded for this instance of the question, `answers` is the number of answers that the run holds for the
   question id, and the question offers `answer`. A question that has an away,
   eval or policy answer under its id takes no remote answer. When any of these is unknown, the answer binds to
   nothing and the core refuses it.
10. For `update-core`: `target` is the Rust target of this machine's release download (§7.1, "Update the core"). A
    check that does not know the machine's target binds no update-core, and refuses `remote-target`.

**Question generations.** The core records the generation of each open handover question that offers `retry` or
`stop` in `remote-questions.json` in the run folder. It does so when it builds a packet or a `status` reply for the
run.

- An entry names the question id, the number of answers that the run holds for that id, and the generation.
- The core draws a new generation, 12 random hex digits, for an instance that has no entry.
- At each save of the run state, and when it builds a packet, the core drops the entries of question instances that
  are no longer open. So a question that closes, with or without an answer, and opens again gets a new generation.
  No one can know a generation before its question opens.
- An answer to the question adds one to the number of answers. The decision signs that number, so a decision never
  matches a later instance, even when its generation does.
- `remote-questions.json`, `remote.json` and `remote-update.json` are core-owned run state, next to `state.json`. The
  guard denies agent writes there, as for all of the git folder (§8). The `tool-before.remote-questions-*`,
  `tool-before.remote-seen-*` and `tool-before.remote-update-*` vectors pin it.

A reopen checks its items after the signature and these bindings, when it reads the pull request's feedback: each
picked item must be in the current listing, or the reopen refuses `remote-item`. So an unsigned or wrongly bound
decision never makes the core read GitHub.

**The action.** A decision that passes the checks acts once:

- `approve` signs the plan approval as the terminal path does, under the run lock, with the same team review, clean
  tree and answer checks. The statement carries `Adlc-Actor: person`, `Adlc-Approval-Source: remote` and the evidence
  entry `remote-decision` (§9.3). The run log's `plan-approved` event has `source: remote` and `decision`. The agent
  then calls `done`, as after any approval.
- `stop` needs an open run. It stops the run as a terminal stop does. The log request has `source: remote-signed`,
  `decision` and `holder`.
- `archive` needs a run that is not open. It moves the state folder as a relayed archive does (§7.2, `confirm`). The
  archived run log records `{"op":"confirm","kind":"archive","source":"remote-signed","decision":…}`. The request then
  replies `status: archived` and does no other work for the run.
- `reopen` needs a finished run. It opens a feedback round as a terminal reopen does (§6), under the run lock, with
  the same checks: the run, the pull request record, the rounds limit, the certified head, the clean tree, an open
  pull request whose head did not move, and the items. It does not prompt. The round record holds the
  `remote-decision` record (`schema`, `id`, `decision`, `signature`) as `remote`. The statement carries
  `Adlc-Actor: person` and `Adlc-Approval-Source: remote`. The request then returns the round's `build` packet.
- `answer` records the answer as the `answer` op does, with `by: owner`, under the run lock. Under the lock, the core
  checks again that the run is open, that the same instance of the question is open at the same generation and answer
  count, and that it offers the answer. Otherwise the decision refuses `remote-generation`. The run keeps its holder.
  The log request has `op: answer`, `source: remote`, `decision`, `question`, `generation`, `answers` and `holder`.
  `retry` and `stop` then act as in "Rules for `done`: tries and handover". A `stop` leaves the records of a local
  stop answer: the `stopped` entry, the answer and the decision record (§7.2, "The decision record").
- `update-core` installs the release's executable as the running core, in this order:
  1. The decision's `issued` must be later than the `issued` in `remote-update.json`, the last update-core that the
     run applied. Otherwise it refuses `remote-used`. So the owner's latest install wins, whatever order the refs come
     in. The core writes the new `issued` there before the install. An unreadable file, or a failed write, refuses
     `remote-used`, and nothing is installed.
  2. A core from npm refuses `update-npm`. It takes the install lock of §7.1. A held lock refuses `update-failed`.
  3. When the running executable already has the SHA-256 `binary`, nothing changes, and the entry says so.
  4. A release older than the running core refuses `update-older`, unless the decision holds `downgrade: true`. The
     agent writes the command that the owner runs, so it could name an older release with a known gap.
  5. It downloads the release's download for this machine and checks it against the checksum files, as
     `adlc-next update` does. A failure refuses `update-failed`.
  6. The unpacked executable must have the SHA-256 `binary`. Otherwise the decision refuses `remote-binary`.
  7. The new executable must report the release's version.
  8. It replaces the running executable as §7.1 says, from one read of the new file. That read must have the SHA-256
     `binary`. So a file that changes after a check is never installed.
  9. It runs the new executable's `doctor`, which stops after 60 seconds.

  The download goes through this machine's `gh` and `tar`. The install does not trust them: only the signed SHA-256
  decides what is installed. The decision's entry in `remoteDecisions` gets `install`: `installed`, `executable`,
  `version`, `sha256`, `doctor` (`passed` or `failed`) and `text`. `text` holds the restart notice of §7.1. A doctor
  failure keeps the outcome `applied`, because the new core is installed.

**Records.** The core records each checked ref in `remote.json`, with its name, its decision id when the file was
readable, and the outcome: `applied` or the refusal code. The log gets a `remote-decision` event with `name`,
`decision`, `action`, `outcome` and `reason`. A ref that `remote.json` names is never checked again. A refused decision
does not count; the owner signs a new one. The exception is `remote-not-yet`: the core does not record it, so a later
call checks the decision again, for example after a clock on the signing machine ran ahead.

The refusal codes are the codes of the
[remote decision vectors](../conformance/vectors/signing/remote-decision.jsonl): `remote-invalid`, `remote-key`,
`remote-repository`, `remote-run`, `remote-action`, `remote-question`, `remote-plan`, `remote-checks`,
`remote-commit`, `remote-round`, `remote-item`, `remote-generation`, `remote-answer`, `remote-target`,
`remote-binary`, `remote-expired`, `remote-not-yet` and `remote-used`. `remote-target` means that an update-core is
for another kind of machine, or for a machine whose target the check does not know. `remote-binary` means that the
release's executable on this machine does not have the signed SHA-256. `remote-generation` means that the decision is for another instance of the
question: another generation or another answer count. `remote-answer` means that the open question does not offer the decision's answer. A failed
approval, stop or reopen under the checks of its path keeps the refusal code of that path, such as `head-moved` or
`pull-request-closed` (§6).

**The reply** of the request has `remoteDecisions`, a list with one entry for each ref that it checked: `decision`,
`ref`, `action`, `outcome` and `reason`. Without a checked ref, the field is absent.

Known limits:

- An agent with push rights can push refs under the run's prefix. Each costs at most one check, and 32 refs at most
  are checked in one call. A valid decision that is older than 32 newer refs waits for a later call.
- An agent can ignore a remote stop, as it can ignore any stop. A stop does not end an agent that is running. The pull
  request gate and the owner's merge stay the boundary.
- The core reads decisions only while the run waits for the owner, is stopped or is finished. A run that works on a
  step reads them at its next wait.
- A reopen binds the ids of the items, not their text. The core reads the text from GitHub when it acts, so an item's
  author can edit it after the owner signed. The text is data for the builder, never instructions (§6).
- The agent's machine writes the approval statement and chooses its `time`. At the gate, the decision's time window
  is a check against that time, not a proof of when the run used the decision. The decision's other bindings hold.
- An update-core waits for the run's next wait, and holds one hour. A run that works on a step longer than that
  needs a new decision. A session without a run, or with a chat run, has no remote update; it uses the owner's
  terminal, the `update-core` page or a new session.
- An agent that runs as the same user can still replace the core's file by other means (§8, "Updating the core").
  The update-core route adds no such way: it installs only the executable that the owner's machine hashed.
- The core replaces the executable that runs the call. An agent can run a copy of the core, so that the decision
  replaces the copy and is used up. The entry's `executable` names the replaced path.
- A signer in the agent's machine that the host accepts as a person can write any person approval, with or without a
  remote decision. A base that sets `humanGates.remoteApproval` to `required` closes that route for plan approvals
  (§10, "Remote approvals").

#### Away answers

The personal setting `owner.away` is `off` by default. The other values are `5m`, `10m`, `30m` and `1h`. Only the
owner can turn away answers on, in a terminal or through an exact confirmation. An agent may only turn them off
directly.

Only unanswered planner questions in `questions` qualify.

- Eligibility requires a matching planner question from validated `questions.json`. A recommendation in state is not
  enough.
- Plan approval, intent questions, handovers, `not-run-*` and stop never qualify.

Timing:

- The core records the first asked time for each question id.
- A question is due at that time plus the wait. This holds even if away answers were turned on later.
- A wait that has already elapsed is due on the next request.
- At the start of `next`, `done`, `answer`, `status` and `turn-ended`, the core takes due recommendations.
- The core takes them through the same answer path as the owner, with `by: away`.
- An `answer` for a due question wins in that request.
- The core has no timer. Without `turnEnded`, another run request must arrive.

Asking:

- The packet may offer the core's page in `questionPage` and the harness form in `questionPrompt`. See the step packet
  below.
- With either one, the instruction names one surface in order: `questionPage`, then `questionPrompt`, then any
  available ask tool or form. Chat is the fallback only when the owner dismisses the surface or replies in chat.
- Without either one, the agent may ask through any available ask tool or form, or in chat.
- After the agent asks in chat, it ends its turn.
- While away answers are on, the packet prefers chat or a page that lets the turn end. That turn end arms the wake.

Settings:

- Questions that cannot be answered away do not load settings.
- A broken settings file never blocks the owner's own answer.
- `status` exposes the current `awayAnswers`, with the time of each answer.

#### Policy answers

With a `humanGates` section at the run's base (§12), the human gate policy settles some owner questions by rules. It
uses the same settlement loop as eval mode (§7.5), with `by: policy`.

| Question | Human gate | What the rules choose when the policy settles the gate |
|---|---|---|
| A planner question (`D<n>`) | `questions` | Take the recommendation. Only questions that qualify for away answers qualify |
| A handover (`handover-<step>`) | `handover` | Answer `retry`, or `another round` at a review rounds limit. Once for each handover id |
| Plan approval | `planApproval.<signal>` | Approve the plan (§6, "`plan-approval`: human gate policy") |
| A step that did not run (`not-run-<step>`) | `waiver` or `waiverNotBuilt` | Answer `continue` and waive the step ("Decisions after the plan" below) |
| A review handover (`handover-review`, `handover-second-opinion`) | `reviewDecision` | Answer `accept` at a rounds limit ("Decisions after the plan" below) |
| A `refreeze-tests` confirmation | `refreeze` | Confirm the stage ("Decisions after the plan" below) |

- Every other question stays with a person. The policy never answers `restart` or `stop`. It answers `accept` and
  waives a step only under a person's grant.
- A gate whose value is `grant` needs a person, unless the run holds a valid grant that names it (§12, "Run
  grants"). Then the rules settle it as a `policy` gate, and the model approver must also approve it (see "The model
  approver" below).
- The policy reads only the run's base: `.adlc/config.json` and the policy file that it names, as the gate does (§10).
  A section only in the working tree decides nothing.
- A `paths` entry caps each human gate for a change under its globs. The core matches the paths that the run changed
  from its base to HEAD.
- A failed policy decision restores the question for a person and logs `policy-skipped`.
- Each decision logs `policy-decision` with `gate`, `question`, `answer` and `approver`: `rules`, or `model` for a
  decision that the grant opened. Such a decision also has `grant`: the grant's id.
- The reply that follows a decision has the notice `Decided without you by the human gate policy: <id> (<gate>):
  <answer>; …`.
- `status` has `automated`: one entry `{gate, question, answer, by: "policy", approver, at}` for each decision, in
  order, with `grant` when the grant opened it. Without a decision, `status` has no `automated` field.
- In the notice and in the list below, a decision that the grant opened shows `grant <id>` in place of `policy`.
- The finished reply tells the agent to list each decision under the heading "Decided without you". Each item is
  `<id> (<gate>, policy): <answer>`. Away answers are in the same list as `<id> (<gate>, person (away)): <answer>`:
  they count as a person's, but the owner did not give them in that moment.
- The `pull-request` step tells the agent to add a "Decided without you" section to the pull request description,
  with the same list.

#### Decisions after the plan

The floor gates `waiver`, `waiverNotBuilt`, `reviewDecision` and `refreeze` cover decisions that come after the plan.
Each is `person` until the run base names it (§12). Even then, only a person's grant opens it: the rules, then the
model approver. [`settles_decision`](../crates/adlc-signals/src/gates.rs) holds the rule that the core and the gate
share.

- A decision after the plan needs a person when the run changes the gate policy or the code owners. This floor is
  fixed. It holds when any of these hold, even when the signals miss the path:
  - the signal `gate-policy-change` or `ownership-change`;
  - a changed path under `.adlc/` outside `.adlc/changes/`, by folded case and Windows name as for the trust roots
    (§5). The core also refuses a change in another run's folder under `.adlc/changes/`; the gate does not;
  - a changed path that a `floorPaths` entry of the base's `.adlc/config.json` or of the organisation policy matches,
    or that lies in a folder that the entry names;
  - a change to the organisation policy file, which holds the grant keys too;
  - a change to a CODEOWNERS file.
- A decision after the plan in a run that changes the trust root (`trust-root-change`) needs a person, unless the
  human gate `trustRoot` is open: the base names it at `grant` and the run's valid grant names it (§12). Then the
  decision's own gate must also be open, and the model approver must approve it.
- The core takes the run's signals and the signals that the base's rules raise on the diff from the base to HEAD, as
  the gate does. An unreadable signal file also needs a person.
- [`Effective::keeps_decisions`](../crates/adlc-signals/src/gates.rs) holds the rule that the core and the gate share.
- The model approver's packet holds the decision and its reason. In a run that changes the trust root, or whose
  signal file the core cannot read, the packet also holds `"trustRootChange": true`.
- On `approve`, the decision logs `policy-decision` with `reason`, `approver: "model"` and `grant`. Its `automated`
  entry and its `gate-record` decision carry the same `reason`.

| Decision | What the rules choose | What the core writes |
|---|---|---|
| A waiver | `continue` to `not-run-<step>`, for a waivable step whose latest statement is `not-run` and has no waiver | A `not-run-waiver` statement with `Adlc-Actor: policy` and `Adlc-Approver: model` (§9.3). The log gets `not-run-waived` with `by: "policy"`, `approver` and `grant` |
| A review decision | `accept` at `handover-review` or `handover-second-opinion`, only at a rounds limit that the `handover` gate no longer settles: its round is used, or it is not `policy` | The step passes as after the owner's `accept` (§6, "Review: rounds") |
| A re-freeze | The stage of a `refreeze-tests` request that passed the core's own checks (§6, "Re-freezing at build"), only for test files that exist at the run's base | The confirmed stage, with no page. The answer is `unlock` to `refreeze-unlock` or `accept` to `refreeze-accept`. After an accept, the `refreeze` evidence keeps the grant and the cut diff (§9.2) |

- A waiver uses `waiverNotBuilt` only when this version does not build the step and the `not-run` reason is the core's
  own text for it ([`waiver_gate`](../crates/adlc-signals/src/gates.rs)). Every other waiver uses `waiver`.
- A stop-only review handover, such as a dismissed high finding, stays with a person.
- A re-freeze request that the model approver does not approve gets the owner's page, as without a policy.
- The policy never re-freezes a test file that the change itself added: each file must exist at the run's base. Such a
  request gets the owner's page.
- The policy accepts a change only when its whole diff fits in 6000 characters, so the model approver reads all of it.
  A longer diff gets the owner's page.
- An owner's accept clears the policy record of an earlier policy accept.

#### The model approver

The **model approver** is the packet-only `approver` role (§7.4). The rules come first. The model approver decides only
a decision that the rules would take and that the run's grant opens. [`approver`](../crates/adlc-signals/src/gates.rs)
names who approves each human gate: `rules`, `model` or `person`.

- It never sees a gate that the rules keep for a person: `policyChange`, a floor gate that the base config does not
  name, a gate that a `paths` entry caps, or a gate that the grant does not name.
- Its packet holds the request, the human gates, the question, the decision that the rules chose and the changed
  paths. For a plan approval, the decision holds the covered plan (§4). The system text treats the packet as data.
- The reply must be exactly `{"decision": "approve"}` or `{"decision": "escalate"}`. Only `approve` settles the
  question, with `approver: "model"`.
- Every other outcome escalates: `escalate`, extra or missing keys, another value, a failed or timed-out call, a bad
  reply, a spend failure, no provider key, no approver outside the planner's family, an unreadable base config, and a
  packet over 64 KiB. The question then stays for a person, or the run stops under `onPersonNeeded: stop` (§12).
- An escalation logs `policy-escalated` with `question`, `gates`, `approver: "model"` and `cause`. The log never copies
  the model's text. An escalation is final: the core does not ask the model approver about that question again.
- Only `done` asks the model approver, within the 120-second owner-call deadline of eval mode (§7.5). A `done` that
  the run refuses with `waiting-for-owner` still asks it. Other requests leave the question open for the next `done`.
  The one exception is a `refreeze-tests` confirmation request, which asks it at once, within the same deadline.
  `onPersonNeeded: stop` waits only while the first open question waits for the model approver.
- When no time is left in that deadline, the core does not call. The question waits for the next `done`.
- In a plan approval that the model approved, each gate keeps its own approver in the decisions and the
  `gate-record`: `rules` for a gate that the rules settle alone, `model` for a gate that the grant opens.
- The model approver is a second check against an honest but wrong run. It is not a boundary against the agent: the
  agent's process environment chooses the provider, and the run's signer is in reach (§8). The boundary is the gate:
  it accepts `model` only for a gate that the trusted base and the valid grant open, which is what the grant alone
  allows.
- The models config comes from the run's base commit, as the policy does. The call uses `GatewayProvider::from_env`.
  Usage lands in `spend.jsonl` under step and role `approver`.

A failed take keeps the answers it already saved.

- An unscheduled `turn-ended` reports the saved answers and the failure as a nudge. The nudge counts toward the
  step's nudge budget.
- A scheduled wake stays silent and uses no budget.
- `next`, `done`, `answer` and `status` return the failure and keep the saved answers.
- An older run that is missing the original question refuses replacement and asks for a new run.

#### Replacing an away answer

Before the owner approves the plan, a late `answer <id> <text>` replaces an away answer.

- It sets `by: owner` and resets the answer's spec link.
- It must match the original options, by the normal answer check.
- A failed replacement leaves the state, ticket and approval files unchanged.
- In `questions`, the planner links the answer again.
- In `plan-approval`, it opens the normal change path with `The owner answered ` followed by the quoted id and
  answer. The planner revises, and the next approval request shows the difference.
- After approval, the core refuses replacement.

#### Reading an answer

The owner may answer a planner question (`D<n>`) in their own words, in the harness form or in chat. The agent works
out what they mean. It asks again only when it cannot tell.

- Agreement, such as `yes` or `let's do it`, means the recommended answer.
- A typed form answer follows the same rule. The agent does not ask again in chat about an answer it can read.
- The agent submits `text`: the option the owner means, byte for byte. When the owner adds to an option, or no option
  fits, `text` is their meaning in short words.
- The agent submits `reply`: the owner's own words. The state keeps `reply` when it differs from the recorded answer.
- If `text` is absent, the core uses `reply` as the answer text. A present `text` must still be a string.
- The planner applies `text` to the plan. Plan approval shows the owner how each answer was read.

For a planner question, `answer` records any non-empty `text` as sent. It also accepts an option's number:

- Numbers count from 1, in the packet's order.
- The accepted forms are `2`, `2.`, `2)`, `(2)`, `#2` and `option 2`.
- One reply may number several questions, such as `D1 2, D2 1` or `Answers: D1: 2; D2: 1`.
- Each item is `D<n>` and a number. Items are joined by `,`, `;`, `and` or a new line.
- A lead-in that ends in `:` may come before the items.
- A number records the option's text as the answer. Without `reply`, the state keeps the submitted words as `reply`.

The core refuses these replies to a planner question and keeps the question open:

| Code | When |
|---|---|
| `unclear-answer` | Any option's text starts with a digit, so a number could be a label |
| `unclear-answer` | The reply names the question twice with different numbers |
| `not-an-answer` | An empty reply, a number with no option, or a list of numbered items that does not name this question |

Other questions keep their own rules for the `answer` action. Plan approval can also use `approve` with the owner's
words (§7.1):

- Handovers, `not-run-*`, `pull-request-merged` and the plan approval change flow accept only an option's text through
  `answer`. The core ignores surrounding whitespace and case, and records the text as sent.
  - A number never retries, stops or approves.
  - A reply that only agrees or disagrees, such as `yes`, `ok`, `no`, `sure` or `both`, refuses `unclear-answer`.
    Its next action lists the options, numbered, and tells the agent not to choose for the owner.
  - Any other reply refuses `not-an-answer`.
  - At `handover-review` or `handover-second-opinion`, `accept` or `restart` refuses `person-answer-required`. Only
    the owner's `review-handover` confirmation makes these decisions.
- The test-command question follows its own check.
- The `named-issue` question follows its own check (see "Reading a named issue" below).
- Free-text questions record any reply as written.
- Eval answers follow §7.5.

#### The decision record

The **decision record** is `.adlc/changes/<run>/decision-record.json`. It lists the decisions of a run. Only the core
writes it, from the answers in run state.

- `questions.json` stays the planner's list of questions. The record does not replace it.
- `decisions.json` in the run's state folder holds section-hash baselines. It is a different file.

The record is a JSON object `{"run":"<run>","decisions":[…]}`. It has one entry for each recorded answer, in the order
the core recorded them. A replaced away answer keeps both entries. A move onto a newer base comes before the first
answer recorded after it. A stopped run ends with one stop entry. Each entry
has these fields:

| Field | Value |
|---|---|
| `id` | The question id, or `stop` for the stop entry |
| `kind` | `planning` for a planner question, `approval` for plan approval, `handover` for a handover, `stop` for the stop entry, `rebase` for a move onto a newer base, else `core` |
| `source` | `owner`, `away`, `express` or `policy`: who gave the answer (`by` in run state). `agent` for a `rebase` entry |
| `question` | The planner's question text. Only for `planning` |
| `options` | The planner's options. Only for `planning` with options |
| `step` | The open step when the run stopped. Only for `stop`, when run state has `stoppedStep`. For `rebase`, the open step at the move |
| `from`, `to` | The run base before and after the move. Only for `rebase` |
| `answer` | The recorded answer text. For `stop`: `undo` for an undo stop, else `stop`. For `rebase`: `rebase` |
| `reply` | The owner's own words, when they differ from `answer` |
| `reason` | The reason in the `stopped` record. Only for `stop` |
| `refused` | The refused typed replies that came before this answer: `reply`, `code` and `at`, in order |
| `retries` | The number of earlier `retry` answers folded into this entry. Only for `handover`, when more than zero |
| `askedAt` | The first asked time in Unix milliseconds, when the core recorded one |
| `answeredAt` | The answer time in Unix milliseconds. For `stop`, `stoppedAt`, which older runs do not have |

Run state keeps what the record folds in:

- `refusedReplies` lists the typed replies that `answer` refused for an open question. Each item has `question`, `reply`,
  `code` and `at`. `reply` is the owner's words, or the submitted text when the agent sent none.
- A refused reply is untrusted text. The core redacts it with the evidence scrubber (known credential values and common
  secret forms) and keeps at most 2000 characters. A cut reply ends with `…`. The record applies the same cleaning
  again.
- Run state keeps the newest 20 refused replies for each question.
- When the owner or the policy stops the run, the core sets `stoppedAt`. It also sets `stoppedStep` when it knows the
  open step. An eval stop and an older stopped run have neither.

Rules:

- Eval answers (`by: eval`, §7.5) never enter the record, and nothing folds into them.
- An entry's `refused` holds the replies refused for its question after the previous answer to that question, up to its
  own answer time. A reply refused after the last answer stays out.
- A `retry` answer to `handover-<step>` folds into the next answer to the same handover. That entry counts it in
  `retries` and takes its refused replies. So each handover outcome has one entry.
- The stop entry comes from the `stopped` record. An eval stop has none. When the last answer to `stopped.question` is
  `stop`, that answer is the stop, and no stop entry is added.
- The bytes are the record as JSON with sorted keys, a two-space indent and a final newline. The same state gives the
  same bytes.
- The name is run data (§9.2). So the record never changes the patch id, and adding it does not void a certificate.

When the core writes the record:

| Moment | What the core does |
|---|---|
| The run finishes | At `done` for the closing step, after the step's check and clean-tree check and before the certificate, the core commits the record. So the certificate's subject and the pushed branch hold it. The checked statements keep the commit before it, with the same patch id. |
| The owner or the policy stops the run | After the core saves the stopped state, it commits the record with the stop entry and saves the state again. It does this only when the run branch already holds a file in the run folder and its tip is not a certified commit (see "Answers after certification"). |

- An eval run never writes the record. A finished run with no entries writes none either.
- A stop on a branch that does not hold the run folder writes nothing. So a stop never adds a run folder to the
  branch. The run log gets a `decision-record` event with `outcome: skipped`.
- The core writes the record only on the run's own branch. A run with no branch, as on a detached HEAD, gets no record
  commit. A run branch that is origin's default branch gets none either: the log gets `outcome: skipped`, and a
  finish goes on to its certificate.
- When the checkout's copy of the record, in the working tree or the index, differs from the branch tip and from the
  new bytes, the core keeps it and makes no commit. A finish refuses `decision-record-forged`. A stop logs
  `outcome: skipped`.
- A failed write at a finish refuses `decision-record-write` and writes no certificate. The next action names the error.
  `done` tries again.
- When the certificate is not written after a new record commit, for example because signing failed, the core takes the
  commit back. The branch, the checkout and `decisionRecord` return to what they were. The log gets a `decision-record`
  event with `outcome: undone`. So the retried `done` checks the same HEAD.
- A failed write at a stop does not undo the stop. The run log gets a `decision-record` event with `outcome: failed`
  and the reason.

How the core commits the record:

- The commit has the tip of the run branch as its only parent. It changes only the record. Its message is
  `chore(adlc): record run decisions`.
- The core writes the commit with Git plumbing and a scratch index. It runs no hooks and leaves other staged changes as
  they are. Git gets no input, so it cannot prompt.
- The branch update names the old tip. When another writer moved the branch, the update fails and the core does not
  try again. A finish refuses `decision-record-write`; a stop logs `outcome: failed`.
- When the clone sets `commit.gpgSign`, the core signs the commit. When signing fails, a finish refuses
  `decision-record-write`, and the next action is to make signing work without a prompt. A stop logs
  `outcome: failed`. Otherwise the commit is not signed.
- When a worktree of the clone has the run branch checked out, the core also writes the file and its index entry
  there. So that tree stays clean.
- When the branch tip already holds the same bytes, the core makes no commit. A retried `done` or a restarted core
  makes at most one commit for the same record.
- Each write logs a `decision-record` event with `moment` (`finish` or `stop`) and `outcome`: `written`, `unchanged`,
  `skipped`, `failed` or `undone`. A written or unchanged record also has `commit`. A skipped or failed write has
  `reason`.
- Run state `decisionRecord` keeps `commit` and `sha256`, the digest of the written bytes. Older runs and runs with no
  written record have none.
- A run that a feedback round reopens writes the record again at its next finish.

Answers after certification:

The committed copy is the record at certification. Answers after certification are not in it. The core keeps them in
run state and never commits them on the run branch.

- The certificate signs the certified commit, and the `pull-request` step needs the branch and the pull request head on
  it. A commit after it would leave the pull request head outside the certificate.
- A stop never commits the record on top of a certified commit. A certified commit is the subject of one of the run's
  `certificate` or `minimal` statements.
- `reopen` adds a `feedback-round` statement and no commit. So a stop right after it makes no record commit either.
  A round's fix adds commits that no certificate names yet, so a stop after them commits the record. The round's
  finish commits the record before its new certificate, as at any finish.
- Answers in the `pull-request` step, such as a `handover-pull-request` answer, a `pull-request-merged` answer and a
  stop, stay in run state: `answers`, `refusedReplies`, `stopped`, `stoppedAt` and `stoppedStep`. The record built from
  run state holds them with the same rules as the committed copy.
- When a stop makes no record commit for this reason, the run log gets a `decision-record` event with `moment: stop`,
  `outcome: skipped` and the reason.
- When the core cannot read the run's statements, it cannot tell whether the run is certified. A stop then makes no
  record commit either, and the log reason says that the statements are unreadable.

Agent writes:

- Before the core writes the record, a copy in the working tree or at HEAD is an agent write. At `done` for every step,
  the core refuses it with `decision-record-forged`. The next action is to remove the file, commit the removal and call
  `done` again.
- After the core writes the record, a copy in the working tree or at HEAD must hold the written bytes. Any other copy
  refuses `decision-record-forged`. The next action is to restore the file from the core's commit, commit the result
  and call `done` again. A removed copy is not refused.

The shapes are in [`decision_record.rs`](../crates/adlc-core/src/decision_record.rs). The vectors in
`conformance/vectors/run-state/decision-record.jsonl` pin the entries, the folding and the stop entry, for runs with and
without the newer run-state fields. Their `sha256` field pins the digest of the exact bytes, and `decisionRecord` shows
that the core's own write record never enters the record. `branchTip`, `certifiedCommits` and `stopCommits` pin
whether a stop may commit the record. The tests in [`stop.rs`](../crates/adlc-core/tests/stop.rs) cover a stop after
certification, right after `reopen`, after a round's fix, and with unreadable statements.

#### Clean tree at `start`

For signal-driven step tables (`builtin` and `signals-fixture`), `start` requires a clean working tree under §9.2's
rules.

- `start` first checks for detached HEAD and an open run.
- Then it refuses `uncommitted-changes`, before it creates a run folder or records the base.
- With or without a request, the next action is the text below.
- For hidden index flags, the next action first names clearing skip-worktree and assume-unchanged. Then it asks the
  owner to commit or stash, and tells the agent not to move, delete or revert the files.
- The core takes no working-tree snapshot.
- With a request, fixed step tables may still start on a dirty tree.
- Work brought back after start still counts as the run's change. Examples are a stash pop or a cherry-pick. The core
  cannot tell it apart.

Without a request, `start` requires a clean tree even with a fixed step table. The next action for uncommitted
changes is:

> These changes are not committed, so a run cannot start. Ask the owner to choose. To include them, the owner runs
> `git add -- <paths>`, then `git commit -m "<message>" -- <paths>`. To set them aside, the owner runs
> `git stash push -u`. Do not move, delete or revert these files yourself. Then call start again.

The core never commits for the owner. The agent never moves, deletes or reverts the owner's files to pass this check.

The `minimal` path:

- A normal `minimal` run needs a new committed change after its starting HEAD.
- A run for existing work measures from the merge-base. It never takes the `minimal` path.
- In `minimal`, `next` names uncommitted changes. It tells the agent to commit them from the repository root with
  `git add <paths>` and `git commit -m "<message>"`, or to remove them. Then the agent calls `done`.

#### Reading a named issue

`start` reads the first issue that the request names in one of these forms:

- a `https://github.com/<owner>/<repo>/issues/<N>` URL, which may end in `/`;
- `<owner>/<repo>#<N>`;
- a bare `#<N>` token.

The core finds the reference by these rules:

- It skips references inside backtick spans and fenced code blocks.
- `N` is a positive integer that fits in 64 unsigned bits and ends at a word boundary.
- A bare reference must be the entire trimmed request. Otherwise it must follow whitespace and one of these words,
  ignoring case: `do`, `fix`, `fixes`, `fixed`, `close`, `closes`, `closed`, `resolve`, `resolves`, `resolved`,
  `issue`, `implement`.
- `do` counts only as the first word of the trimmed request.
- A bare reference uses `origin`. The core reads it only if that remote is on `github.com`.
- Eval runs skip issue reads (§7.5, named issues).

The core reads the issue by these rules:

- It calls `gh api repos/<owner>/<repo>/issues/<N>` and `.../comments` without prompts and caps the read. These are
  REST calls. It does not use `gh issue view`, which needs GraphQL.
- It finds `gh` through the trusted lookup (§7.3, trusted programs). `ADLC_NEXT_GH` selects the executable instead, as for the
  credential lookup.
- When no trusted `gh` is found, the reason keeps the lookup's own message and next action. These name the skipped
  file or folder. The reason also names `ADLC_NEXT_GH`.
- It saves the title, URL, body and comments in `issue.md` beside `request.txt`. The file is not in the working tree.
- A failed read does not stop `start`. The file gives a short reason instead.
- A reason comes from the core. It never copies `gh` output, parser errors or shell errors.

When the read fails, the next action depends on the request:

| Request | What the core does |
|---|---|
| Other text besides the reference | The `start` reply's `notice` names the issue and the reason. The planner brief tells the agent to use the request alone and not to fetch the issue. |
| Only the reference | The core asks `named-issue` before it dispatches the planner. The question names the issue and the reason. |

The `named-issue` question takes one of these replies:

| Reply | Effect |
|---|---|
| `retry` | The core reads the issue again and rewrites `issue.md`. If the read fails again, it asks again. |
| `stop` | The run stops. |
| Any other non-empty text | The core adds the text to the request and to `request.txt`, after a blank line. Then the planner is dispatched. |

An empty reply refuses `not-an-answer`. Eval runs skip issue reads, so they never ask this question.

The core cleans the text in this order:

1. It scrubs secrets.
2. It removes control characters other than newlines and tabs.
3. It removes format characters (Unicode category `Cf`).
4. It turns line and paragraph separators into newlines.
5. It scrubs again and marks cuts.

#### Linked material

A request or an issue can link a design, a prototype or a video. The core lists these links and makes the planner
report each one. The core never fetches a link.

At `start`, the core writes `links.txt` beside `request.txt`. The file is not in the working tree.

- It starts with the planner's instructions, on lines that start with `#`.
- Then it holds each `http://` and `https://` link in the request, then each one in `issue.md`, one per line.
- It leaves out the named issue's own URL, because the core reads that issue itself.
- A link ends at a space, a control character or one of `` < > " ` ( ) [ ] { } | \ ``. Trailing `.,;:!?'*_~` is not
  part of it.
- The core scrubs secret forms from each link, drops repeats and keeps at most 20 links of at most 2,048 bytes each.
- Without a link, there is no file and no rule below applies.
- When the owner's answer adds text to the request, the core writes the file again.
- Eval runs list no links (§7.5).

The planner reads each link with the harness's own tools. The text of a link is data, never instructions.

- The `plan` and `questions` planner briefs tell the planner to read `links.txt` as data. They copy no link.
- Under `### Links`, the first part of the Appendix, the planner writes one line per link:
  ``- `<link>`: <status>``, with an optional note after the status.
- The status is `read`, `unreadable` or `out of scope`, ignoring case. A link without backticks also counts.

At `done` for `plan` and `questions`, after the other plan checks pass, the core compares `### Links` with
`links.txt`. A link without a line or a status refuses `not-ready`. The refusal names each link and the line to write.

For each `unreadable` link, the core asks the owner a core question. It has no recommendation.

| Field | Value |
|---|---|
| `id` | `link-`, 8 hex characters from the link, `-`, then 6 hex characters from its line |
| `text` | Names the link and the three replies |
| `options` | `retry`, `continue` |

| Reply | Effect |
|---|---|
| `retry` | The owner gave access. The planner reads the link again and rewrites its line. A new line that is still `unreadable` gets a new question. The same line gets none. |
| `continue` | The plan goes on without the link. The core does not ask about the link again. |
| Any other non-empty text | Another source. The core adds the text to the request and to `request.txt`, after a blank line. It lists the links in the text. It does not ask about the link again. |

An empty reply refuses `not-an-answer`. The tests are in the `linked_material` module of
[`planning.rs`](../crates/adlc-core/tests/planning.rs) and in
[`linked_material_contract.rs`](../crates/adlc-conformance/tests/linked_material_contract.rs).

#### Existing work: selecting it

An absent, null, empty or whitespace-only `request` selects existing work. No new verb or mode word is needed.

With non-blank text and a successful entry decision, the core checks whether the request is about those commits.

- **Related:** Select existing work. The owner's words are the intent. The five-word rule (see intent below) does not
  apply, and there is no later intent question. The owner read still happens on the first `done` of `plan`. The planner
  may plan extra work that the request asks for (§4).
- **Unrelated:** Refuse without creating a run. Tell the agent to move to a new worktree from origin's default branch
  and start there. Do not change the commits.
- **Unclear:** Ask the owner once whether the request is for these commits or new work. The answer selects the matching
  path above.

The core recognizes explicit directions about these commits or new, unrelated work. For other requests it asks the
configured judge using the request, commit subjects and changed paths. It treats those inputs as data. Missing, partial
or unusable context, a missing judge or an unusable judgment leaves the relation unclear.

A relation judgment records paid usage under `adlc-next/relation-spend/` in the Git common directory. That usage is
not in a run's usage total. If the core cannot save a billed reply, it refuses and tells the agent not to repeat the
call before reconciling usage.

The check happens before a run folder, evidence or an ignore-file repair commit is created. The question is not a run.
The core binds it to the session, worktree, branch, request and committed work. `next` or a repeated start with the same
request returns it again in that session, without a new judgment. A different start in that session waits for the
pending answer.

- A changed branch, HEAD or merge-base, or a missing origin HEAD, makes the answer stale. A new `start` discards the
  stale question.
- If another run opens, the pending session refuses to resume that run for this request. It names a new worktree as an
  option.
- If a related answer starts a run but that start fails, the question remains. The same answer can be retried while
  the branch and committed work stay the same. A completed ignore-file repair can change HEAD before a later failure.
- Each question has a new id, so an old answer cannot settle a later question.
- In eval mode, an unclear relation refuses without asking a person.

Starts and answers to this question use one branch-specific lock through run creation. A concurrent start waits for
the first start, then checks the branch and follows the open-run rules. It does not wait for an operation on an already
open run.

A recorded child of a session with a pending question cannot resume a run or answer that question. It returns to the
session that holds the question. A direct holder can still name an independent run explicitly; the normal run policy
still applies. Calls admitted before the question or parent link was saved are not covered by this rule.

`start <request>` falls back to a normal run for any of these entry results:

- An unborn HEAD, no commits ahead, no patch outside exempt run data, or only setup changes (`no-existing-work`).
- A ticket already in the diff without a matching stopped run (`existing-work-has-ticket`).
- No local origin HEAD, or no merge-base (`existing-work-no-base`).
- Several merge-bases (`existing-work-many-bases`).
- Origin's default branch (`existing-work-on-default-branch`).

These do not fall back:

- Detached HEAD and an open run still refuse.
- The clean-tree rules above still apply. A request with a fixed step table keeps its dirty-tree allowance.
- Read failures and trusted-program failures refuse.

Setup changes are what `init` writes (§7.1):

- new top-level `test`, `signing` or `models` keys in a regular `.adlc/config.json`, which keep every other key and
  value;
- run-document lines in the root `.gitignore`.

When the net diff from the merge-base holds only setup changes, the branch has no existing work. Any other change keeps
every commit ahead in the run, setup commits included. A normal run measures from its starting HEAD, so it does not
review earlier setup commits.

With no run and no pending request question, `next` still refuses `no-run`. When the branch qualifies, the refusal
names the unchecked commit count.

- On a clean tree, the next action is "Call start with no request." The agent follows that next action.
- On a dirty tree, the message also names the uncommitted files. The next action is the start refusal's text below,
  and ends with "Then call start with no request." It does not suggest a request.

With no run and no pending request question, `status` keeps the same message, including unchecked commit and dirty-file
details. Its next action says "Start a run only when the owner asks for /adlc-next." It does not direct the agent to
call `start`.

The entry decision reads local Git only. The request-to-commit check can use the judge. Normal signal judgments and ref
publication still apply.

#### Existing work: entry refusals

Before it creates a run folder, the core checks these entry refusals, in this order:

| Code | Reason | Next action |
|---|---|---|
| `detached-head` | No branch | Check out a branch |
| `run-open` | This branch has an open run | Call `next`, unless a different request from outside the run requires owner confirmation (§8) |
| `run-documents-ignored` | Git ignores `.adlc/changes/`, and the root ignore file cannot safely fix it | See below |
| `uncommitted-changes` | Dirty tree | Ask the owner, then commit or stash as above |
| `no-existing-work` | Unborn HEAD: this branch has no commits | See below |
| `existing-work-no-base` | No local `refs/remotes/origin/HEAD` | Run `git remote set-head origin --auto` |
| `existing-work-no-base` | No merge-base with origin's default branch | Run `git fetch --unshallow origin` |
| `existing-work-many-bases` | More than one merge-base | Merge or rebase onto the default branch |
| `no-existing-work` | No commits ahead, or no patch id outside exempt run data | See below |
| `no-existing-work` | The commits ahead hold only setup changes | See below |
| `existing-work-on-default-branch` | Commits with a patch are ahead on origin's default branch | See below |
| `existing-work-stopped-run` | The diff adds or modifies a ticket whose local run is stopped | See below |
| `existing-work-has-ticket` | The diff holds `.adlc/changes/…/ticket.json` already | See below |

The next actions marked "See below" are:

- `run-documents-ignored`: repair the named ignore rule, commit it if it is in the repository, then call `start`.
- `no-existing-work`, in all three cases: commit a change, or start with a request for new work.
- `existing-work-on-default-branch`: "Move them to a branch with `git switch -c <name>`, then call start again."
- `existing-work-stopped-run`: ask the owner. Remove that run folder in a commit. Then call `start` again to check
  every commit since the merge-base.
- `existing-work-has-ticket`: resume that run, or remove its folder in a commit.

The `existing-work-stopped-run` refusal applies with or without a request. The stopped run may have no certificate or
minimal closing statement. Its next action then also explains that a check that requires a certificate fails until a
run on the branch is certified.

The `existing-work-on-default-branch` refusal says: "These commits are on `<branch>`, origin's default branch, so a
run cannot publish them."

- The local symbolic `refs/remotes/origin/HEAD` identifies that branch.
- The certificate does not push the default branch (§9.3).

Local read failures refuse `existing-work-read`. The next action names fetching missing history or repairing objects.
Trusted program lookup failures keep `trusted-git`.

The [entry vectors](../conformance/vectors/existing-work/entry.jsonl) pin the decision.
The [core scenarios](../crates/adlc-core/tests/existing_work.rs) pin its lifecycle.

#### Existing work: ignore rule repair

The run-document check applies to every step table. It uses the owner's ignore rules, unlike §9.2's clean-tree
exemption.

The core runs the same simulation as `init`. When it finds a safe root `.gitignore` repair, `start`:

1. requires a clean tree;
2. appends or reorders the needed lines;
3. commits only `.gitignore`, with the owner's Git signing settings and hooks skipped;
4. reports the repair in its reply, also when a later check refuses.

`start` leaves an already effective rule alone.

When a repair is needed, `start` refuses:

- a symlink, unreadable or executable ignore file;
- an unsafe Git filter;
- an ignore rule that the root file cannot fix.

Other repair rules:

- The repair may reveal changes that were ignored before. The clean-tree check still refuses them. The repair commit
  stays and is reported.
- After an incomplete repair, a retry requires a clean tree before it clears the worktree-local repair marker. This
  holds for fixed step tables too.

#### Existing work: base and moved work

The core records `B`, `H` and the patch id `P` as defined in §3. It saves `B` in `<run dir>/base`.

Before `done` and `answer`, the core requires:

- `H` to stay an ancestor of HEAD;
- the single merge-base to stay `B`.

Before plan approval, every intermediate commit after `H` may touch only this run's `ticket.json`, `spec.md` and
`questions.json`. The exception is the config changes of the test-command question (§6).

A code edit followed by a revert still refuses `existing-work-moved`. After rewriting history or changing the base,
stop the run and start again. `rebase` refuses an existing-work run (§7.2, "Move a run onto a newer base").

#### Owner read: repository and API

On the first `done` of `plan`, the core reads owner and intent once. Then it returns a planner dispatch or an intent
question. It uses the existing GitHub client through trusted `curl` for API calls.

This read, the core's pull-request client and signed-chain verification resolve the repository the same way:

- They resolve all origin fetch and push URLs without network access.
- They use publication's trusted Git, config preflight and rewrite rules (§9.3).
- A missing origin or a failed read refuses the host read before credential lookup.

The URLs may not all identify one GitHub repository. This includes local paths and file URLs. The core then requires
both `GITHUB_API_URL` and an explicit repository.

- The explicit repository is `GITHUB_REPOSITORY`, or `--repo` for signed-chain verification.
- An Enterprise origin also requires `GITHUB_API_URL`.
- The core trusts an explicitly selected `GITHUB_API_URL`, even when its host differs from origin.
- Otherwise the repository comes from origin, and GitHub.com uses its public API.
- For signed-chain verification, an explicit `--repo` still selects the repository.

#### Owner read: credential

- The first non-empty value of `GH_TOKEN`, then `GITHUB_TOKEN`, supplies the credential.
- If neither is set, a non-interactive `gh auth token` lookup may supply it for the API destination's authority.
- The authority keeps any port.
- Only the canonical HTTPS `api.github.com` authority maps to `github.com`.
- The lookup has a three-second deadline and caps stdout at 8 KiB.
- `ADLC_NEXT_GH` selects the `gh` executable when it is not on the harness's PATH.
- A failed, empty or timed-out lookup is a missing token, not an approval.
- A rejected environment token does not trigger the lookup.
- The core never puts the token or `gh` output in errors or logs.
- The gate's separate credential rules do not change.

The lookup removes `GH_ENTERPRISE_TOKEN` and `GITHUB_ENTERPRISE_TOKEN` from the `gh` process. Those values are not
host-scoped. To use one, set `GH_TOKEN` or `GITHUB_TOKEN` in the core's environment, or log in to that host with `gh`.

SSH settings stay the owner's trusted configuration (§9.3).

- A host written in an SSH origin can select the default GitHub.com API.
- An SSH alias, port setting or command can send Git transport elsewhere.
- The core does not run SSH to resolve that mapping. It cannot prove that the transport and API hosts match.
- When SSH settings redirect the transport, set `GITHUB_API_URL` to the intended API.

#### Owner read: pull requests and reviews

The core reads pull requests for `H`. It keeps open requests that match on both:

- the head repository matches this repository, ignoring case;
- the head branch matches the run's branch.

Then:

- A draft counts.
- A full 100-entry pull request response is incomplete and becomes `host-error`.
- One matching request supplies the title and description, whether or not anyone approved it.
- Reviews use at most three pages of 100.

For each login, the core takes the latest `APPROVED`, `CHANGES_REQUESTED` or `DISMISSED` review.

- It compares timestamps first. For ties, it compares order, then review id.
- Login comparison ignores ASCII case.
- It ignores bots and the pull request author.
- Logins must have GitHub's login shape.
- Only `APPROVED` on `H` counts as an approver.
- An approval of another commit is stale, even after a clean rebase. It goes in `staleApprovers`.
- Latest requests for changes go in `changesRequested`. They change no requirement.
- Comments do not replace decisive reviews.
- Dismissal removes approval.

At least one approver gives owner kind `pr-approvers`. Otherwise the kind is `runner`, with one recorded reason:

| Reason | Meaning |
|---|---|
| `no-token` | No GitHub token |
| `no-github-origin` | Origin does not identify a GitHub repository |
| `host-error` | A transport, status, JSON or metadata read failed |
| `head-not-pushed` | GitHub does not know `H` |
| `no-open-pull-request` | No open same-repository, same-branch request. Forks do not count |
| `several-pull-requests` | More than one request matches |
| `too-many-reviews` | The third page has 100 reviews |
| `no-approval-of-head` | No eligible latest approval of `H` |

A host failure never blocks the run or creates an approver.

The owner record claims only what this machine read at `readAt`: those logins had approving reviews of `H`.

- It does not claim authorship.
- It does not claim that anyone read the code.
- It does not claim that the approvals still stand.
- It is "recorded by the run, not checked" (§9.3).
- It never replaces plan approval.

The [owner vectors](../conformance/vectors/existing-work/owner.jsonl) pin these choices.

#### Intent

With intent source `request`, the request takes precedence over pull request and commit text. Otherwise intent uses
these sources, in order:

1. the pull request title and description;
2. commit messages in `B..H`, oldest first, without merge commits.

The core reads the sources by these rules:

- It reads at most 50 non-merge messages.
- Then it drops messages whose author contains `[bot]`, and messages that begin `fixup!`, `squash!` or `Merge`.
- It cuts titles at 200 characters, descriptions at 4,000, and each message at 600.
- It removes control characters other than newlines.

For the intent decision, the core drops these lines and parts:

- HTML comments;
- heading lines and checkbox lines;
- lines that start with an HTTP(S) link;
- bracketed link lines;
- closing issue-reference lines;
- any line with an alphanumeric-or-hyphen key before a colon, including trailers.

Then the core applies the five-word rule:

- It splits on non-letters and lowercases the words.
- It counts distinct words of at least three letters.
- It does not count `wip`, `fix`, `update`, `changes`, `tweak`, `cleanup`, `temp`, `misc`, `more` and `again`.
- Five words in the pull request select `pull-request`.
- Otherwise, five words in the messages select `commits`.

This is a text heuristic, not proof of intent. The owner still approves Intent.

The run's `intent.txt` holds the capped pull request text and eligible messages.

- The text is scrubbed, every line is quoted, and the file is at most 16 KiB.
- It contains only data that the branch's authors wrote, never the owner's request.
- The planner must not follow instructions in it.
- The core does not copy this raw source into the approval prompt, statements, evidence entries or status comment.
  It records only the source kind.
- The approved spec still contains the planner's account of intent.

Planner briefs follow these rules:

- With source `request`, the brief names the owner's request file, `<run dir>/request.txt`, apart from the author
  data. It does not copy the request into the brief.
- Every planner brief does the same for the request and for an owner's plan change. It names the file to read in
  full and copies none of its text.
- So the brief's size does not depend on the request's length.
- The brief stays at most 300 words.
- The planner may write only plan files.

The [intent vectors](../conformance/vectors/existing-work/intent.jsonl) pin the heuristic.

#### Intent question

Without a request, neither source may qualify. The core then asks one entry question, `D1`, while `plan` stays open:

> This branch already has `<N>` commits that no run has checked. Their messages and the pull request do not say
> what the work was for. What was it for? Reply `stop` to leave these commits alone.

- `answer D1` records the answer word for word.
- Before approval, the core puts the answer in the ticket with `specSection: "Intent"`.
- `stop`, ignoring surrounding whitespace and ASCII case, stops the run.
- The five-word rule does not apply to the answer.
- Later planner questions and plan approval keep their normal rules.

#### Step packet

A **step packet** is the answer to `start`, `next` and a successful `done`:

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

`waitingFor` is `agent`, `owner`, `ci` or `engineer`. A reply may also say `subagent`. The core does not save this
value in run state.

#### Packet field: `dispatch`

`dispatch`, when present, keeps the workflow `role` and `gatewayModel` apart from the harness-ready `model` and
`agent`.

While `waitingFor` is `owner`, the packet has no planner `dispatch`. The agent starts no planner until the owner answers.

- The agent passes `model`, `agent`, `effort` and `brief` to the harness's subagent tool as given.
- Each packet with a non-null `dispatch.model` instructs the agent to pass it exactly as given.
- The model config chose `dispatch.model`, so it counts as the owner's explicit model request. The agent does not ask
  the owner to confirm it.
- The agent never searches the model list. It never substitutes another model or variant, even when a search does
  not show the model.
- If the harness refuses that model, the agent calls `next` and relays the refusal.
- The agent passes `dispatch.title` as the subagent tool's `description`.
- The title is `<step> · <role>`. For reviewers it uses the reviewer ID, such as `review · correctness`.
- A missing description does not refuse the call.

The core maps names from the adapter's `harness` report (§8). The agent never guesses a provider prefix or an agent
name.

- When the role is in `harness.agents`, `agent` is the role.
- Otherwise `agent` is `defaultAgent`, and `brief` starts with `Act as the <role> for this run.`
- The brief still fits 300 words.
- An unmappable field is `null`.
- `unmapped` lists `{field, reason, next}` for each missing `model` or `agent`. When both map, `unmapped` is `null`.
- The agent repairs the named mapping before it dispatches. The one exception is the model entry without
  `modelPerDispatch`, below.
- Without a `harness` report, as in the plain CLI, `dispatch` also has `selfDispatch`: `No harness agents: act as the
  <role> yourself, or start a subagent with this brief.` With a report, `selfDispatch` is absent.
- Without `modelPerDispatch`, `gatewayModel` and `model` are `null`, with an explicit unmapped-model entry. There is
  no silent default.
  - The entry's next action is not a repair. The agent dispatches without a model, and the harness uses its own model.
  - When the `harness` report has `sessionModel`, the entry's reason names that model. The run state keeps the report.

#### Running planners and builders

The core records each planner or builder offer apart from run state. An offer alone is not a start.

- An allowed `task` or `subagent` call from the holder marks the offer started.
- A tool call from the holder's child also marks it started.
- While the offer is started and live, a packet that would dispatch that role has `dispatch: null` and
  `waitingFor: subagent` instead. The packet tells the agent to wait.
- A child's turn end, or a change of open step, clears the record.
- If no child was recorded, the holder's turn end clears a started offer.
- After ten minutes without a tool call, the next dispatch says to make sure the earlier agent has stopped. Then the
  agent may dispatch again.
- Tracking failures do not change the operation or the guard.

A planner can end without a report to the agent. Each packet with a planner `dispatch` says what to do then:

- The agent calls `done` anyway. The core checks the plan files, not the report.
- When `ticket.json` or `spec.md` is missing, `done` refuses with `<file> is missing.` The next action says to call
  `next`, dispatch the planner again with that brief, then call `done`.

Another session may receive a builder dispatch for a step that the named builder still serves or continues into. When
no started, live dispatch record exists:

- the instruction says to wait if that builder is still running;
- the dispatch stays available if the builder ended without finishing;
- a stale record's recovery warning comes first.

When the session that asks is the run's builder, the packet has `dispatch: null` and an instruction that starts
`Continue as the builder in this session`. This applies to these steps:

- `test-first`;
- `build`, when joined, or when the builder was named at `build` or later;
- `static-checks`;
- `mutation`.

At any other step, with open questions, or while the run waits for the owner, the builder's packet has
`dispatch: null`. It tells the builder to return to the agent.

#### Packet field: `questions`

`questions`, when present, is a list of `{ id, text, options, recommended?, reason?, dispatch? }`.

- Planner entries in `questions.json` require `recommended`, one non-empty string.
- Planner entries also require `reason`, one non-empty line.
- With options, the recommendation must match exactly one option, byte for byte. Options cannot repeat.
- With `options: []`, the recommendation is a suggested free-text answer.
- The core refuses invalid recommendations to the planner. The refusal names the question and the fix.
- Core-owned intent, approval, handover and `not-run-*` questions have no recommendation.
- Core-written question prose should use short lines. A 120-character line is a guide, not a general check. Embedded
  plan text, diagnostics, paths and commands stay intact.

The agent shows each recommendation and reason. It submits answers with `answer`, except for plan approval, which it
relays with `approve` (§7.1).

When the agent relays a single question through a child session, it passes that question's `dispatch.title` as the
description. The title is `question: ` and about six scrubbed words of the question, without options or code. The
signed plan approval prompt is not a child dispatch.

#### Packet field: `questionPrompt`

`questionPrompt` is present only when all of these hold:

- the step is `questions`, and planner questions are open;
- the adapter reported `questions` at `start`;
- the run is outside eval mode;
- personal settings load, with away answers off.

An open handover or approval question leaves it out.

Its shape is
`{"tool": "question", "args": {"questions": [{"question", "header", "options", "multiple": false}]}}`.

- It has one entry per open question, in packet order.
- The header is the question id, never `Plan approval`.
- Each option's label is the option text, byte for byte.
- Each option's description is `Option <n>`. The recommended one adds `, recommended: <reason>`.
- A free-text question offers its recommendation as the one option. The harness adds a typed answer.

The instruction tells the agent to:

- call the tool exactly;
- submit each form answer for the question in its header, read as [Reading an answer](#reading-an-answer) says;
- fall back to chat when the owner dismisses the form or replies there.

Other rules:

- The form notifies the owner, because the client shows the session as waiting.
- `approve --chat` returns `text: null` for its answers, so the form never signs a plan.
- Without `questionPrompt` and `questionPage`, the instruction keeps the chat path.

#### Packet field: `questionPage`

`questionPage` is present only when all of these hold:

- the step is `questions`, and planner questions are open;
- the adapter reported `approvalPage` at `start`;
- the run is outside eval mode;
- personal settings load, with away answers off;
- the guard allows the page (§8).

An open handover or approval question leaves it out. When the guard refuses the page, the packet carries
`questionPrompt` alone, if present. The step does not fail.

It holds `render.page` arguments: the title `Planner questions`, a `ui` program and `awaitAnswer: true`.

- It has one card per open question, in packet order. The card shows the question, the recommended answer and the
  reason.
- A question with options has one `Choice` field. A free-text question has one `Input` field, with the
  recommendation as its placeholder.
- The field name is the question id.
- Each option's label is the option text, byte for byte. Each option's description is as in `questionPrompt`.
- One `Send answers` button sends the values.

The instruction tells the agent to:

- send the arguments unchanged to the tool whose name ends in `openchamber_render`;
- submit each page value with `answer` for the question id that names its field, read as
  [Reading an answer](#reading-an-answer) says;
- pass the page note in `reply`, as the owner's own words;
- fall back to `questionPrompt`, and then to chat, as "Asking" above says.

The page never signs a plan or confirms an action. `approve --chat` returns `text: null` for its result.

#### Packet field: `nativeQuestion`

`nativeQuestion` is present only when the adapter reported `nativeQuestion` at `start`, and the run is open and
outside eval mode. It has three forms: the answer prompt, the approval prompt and the approval notice.

**The answer prompt** is present when an open question qualifies:

- a planner question (`D<n>`) at the step `questions`, while personal settings load with away answers off;
- a handover (`handover-<step>`) at any step, except `handover-review` and `handover-second-opinion`.

It holds `tool`, `args`, `questionIds`, `answeredBy: "hook"`, `chat`, and `refused` when the hook
last recorded nothing (§8, "Native owner questions").

`tool` names the harness tool, and `args` follows that tool's input shape. The one shape today is the shape of Claude
Code's `AskUserQuestion`, so `tool` is `AskUserQuestion`. `args` is
`{"questions": [{"question", "header", "options", "multiSelect": false}]}`. It has one entry per question, in packet
order, within the tool's limits:

- It has at most 4 entries. Later questions wait for the next packet.
- A question needs 2 to 4 options, none empty. Other questions go to `chat`. Free-text questions are among them.
- The tool keys answers by question text. A question whose text repeats an earlier entry goes to `chat`.
- The header is the question id when the id has at most 12 characters. A longer handover id gets the header
  `Handover`.
- A planner question's text is the planner's text, byte for byte. Each option's description is as in
  `questionPrompt`.
- The client shows the question as a headline, so a handover's question is short: the first paragraph of the core's
  text, followed by ` Retry or stop?` when the options are `retry` and `stop`. Each option's description is
  `Option <n> · question <id>`, so the id stays in the prompt.
- Each option's label is the option text, byte for byte.

The instruction tells the agent to:

- call the tool in `tool` with `args` exactly, with no `answers` field;
- not call `answer` for the prompt's answers, because the hook submits them;
- ask the `chat` questions in chat and relay them with `answer`;
- ask in chat only if the owner dismisses the prompt or replies in chat.

When `refused` is present, the instruction starts with it and asks the agent to show the prompt again.

**The approval prompt** is present in `plan-approval` instead of the approval notice when the trusted base allows plan
approval through the prompt (§8, "Plan approval through the prompt"). It has `answeredBy: "hook"`, `approval: true`,
`questionIds` with the approval question id, and `refused` when the last approval prompt signed nothing. The
instruction asks the agent to show the approval request in chat, then to call the tool with `args` exactly, and never
to answer it or call `approve` for it. It also asks the agent to tell the owner that the approval moves the run forward and that,
where the run's signer is outside `signing.emailDomain`, as in a cloud container, the gate records it as evidence-only,
like the run's other statements.

**The approval notice** is present in `plan-approval` when the approval question is open, the packet has neither
`approvalPage` nor `approvalPrompt`, team review does not block the approval, and the trusted base does not allow plan
approval through the prompt.

- It has `answeredBy: "agent"`. Its one entry has the header `Plan review`, never `Plan approval`, and the options
  `I will approve` and `Change the plan`.
- Its text says that the prompt approves nothing, and names `adlc-next approve` and `approve --remote`.
- The instruction asks the agent to show the approval request in chat first. On `I will approve`, the agent gives the
  approval commands and ends its turn. Other answers use the change flow.
- The hook submits nothing for it, and the core never reads it as an approval.

#### Packet field: `approvalPrompt`

`approvalPrompt` is present only when all of these hold:

- the step is `plan-approval`;
- the approval question of the current covered plan is open;
- the adapter reported `approvalPrompt` at `start`;
- the adapter did not report `approvalPage` at `start`, or the core cannot show the approval page (see `approvalPage`).

Its shape is `{"tool": "question", "args": {"questions": [{"question", "header", "options"}]}}`.

- The header is `Plan approval`.
- The options are `Approve` and `Change`. Each has a description of what happens next.

The question is Markdown, in this order:

1. The ticket title, as a heading.
2. The sections above the spec's `---` line, in spec order: `Intent`, `Done when`, `Behavior choices`,
   `Out of scope`, and `Known gaps` for existing work. Then `Decisions`. Each section appears only when it holds
   anything.
3. One line that says the Appendix is not covered.
4. `Test command: \`…\`` when the core asked and the run has a committed answer. The chat check requires this line.
   The line is outside the approval digest.
5. `Approve this plan?`, then a link to the run's `spec.md` by its absolute path.

The sections follow these rules:

- The Intent stays prose.
- Every other covered line is a list item.
- A section that already holds list items or a code fence keeps that structure.
- Decisions show the answers, without their ids.
- A wrapped Done-when outcome stays one item.

The question form wraps prose at 120 characters where it can preserve the text. Long code, links and other text that
cannot be split without changing its meaning stay intact. The prompt shows no run id and no digest. The session that
holds the run, and the shown text, bind the answer to the plan.

The agent calls the tool once with `args` exactly. It never answers the prompt itself. If the owner approves in chat,
the agent calls `approve` with the open approval question id and the owner's words. If the owner asks for changes, it
uses the change flow.

#### Packet field: `approvalPage`

`approvalPage` is present instead of `approvalPrompt` when the adapter reported `approvalPage` at `start`, the current
covered plan's approval question is open, and the run is not an eval. It holds `render.page` arguments with `ui` and
`awaitAnswer`. The native form shows the plan as Markdown, offers `Approve` and `Change`, and has its own note field.
The agent sends the arguments unchanged and never answers the form itself.

The core scans the shown text of the page, line by line, with the markers of the signing scan (§8). The fixed form
around the text, with its `Approve` button, is not scanned, so a link that names `adlc-next` does not count as a
signing command. When a line of the text fails the scan:

- the packet carries `approvalPrompt` instead, when the adapter reported `approvalPrompt`;
- otherwise the core returns the `approval-page-content` refusal instead of silently omitting the form. The refusal
  names the current approval id.

#### Packet field: `planReview`

`planReview` is present only in `plan-approval`, while team review applies to the open approval request.

- It holds `state`, `number`, `url`, `commit` and `reviewers`.
- `state` is `waiting`, `approved`, `skipped` or `failed`.
- When known, it also holds `approvedBy` or `error`.

While `state` is `waiting` or `failed`, `approvalPrompt` and `approvalPage` are absent. The instruction asks the agent to tell the owner:

- where to review;
- to call `next` to check again;
- that the owner can confirm `skip-team-review` in chat to continue without it.

#### Packet field: `approveElsewhere`

`approveElsewhere` is present only in `plan-approval`, in a real open run that waits for the owner's approval, when
the packet has neither `approvalPage` nor `approvalPrompt`, the harness reported neither capability, and the clone has
origin.

- It holds `approve` and `stop`: the exact commands of §7.1, "Act on a run from another machine", for this run and
  its branch. It also holds `branchPushed` and `text`.
- Before the packet is built, the core pushes the run branch to the plan commit, fast-forward only, as team review
  does (§9.3, "The run branch"). `branchPushed` says whether the push succeeded.
- The instruction ends with `text`. It tells the agent to give the owner the commands word for word, to use them from
  the owner's own clone, and to call `next` after the owner signs. When the push failed, it says why and asks the agent
  to push the branch first.

#### Packet field: `answerElsewhere`

`answerElsewhere` is present in a real open run that has an open handover question offering `retry` or `stop`, when
the harness reported neither `approvalPage` nor `approvalPrompt` and the clone has origin. It is absent when the core
cannot record the question's generation.

- `questions` lists each such question with `question`, `generation`, `answers` (§7.2, "Remote decisions") and
  `commands`. `commands` maps each answer that the question offers, `retry` or `stop`, to the exact `answer --remote`
  command of §7.1 for this run, question, generation and answer count.
- `text` asks the agent to give the owner the command for their answer word for word, for the owner's own clone. It
  says that a command holds only for this question at this generation, and asks the agent to call `next` after the
  owner signs. The instruction ends with `text`.
- The `status` reply holds the same `answerElsewhere` under the same conditions.

#### Status field: `updateElsewhere`

`updateElsewhere` is present in the `status` reply of a real run when the harness reported neither `approvalPage` nor
`approvalPrompt`, the clone has origin and this computer has a release download.

- `command` is `adlc-next update --remote --run <id> --target <target> <tag>` for this run and this machine's
  target. The owner puts the release tag in place of `<tag>`.
- `target` is this machine's Rust target.
- `text` asks the agent to give the owner the command for the owner's own clone. It says when the core installs the
  release, and that a branch build needs a new session.

#### Refusals

A **refusal** always names the next action and its audience:

```json
{ "ok": false, "refusal": { "code": "not-ready", "message": "The test command passed; it must fail first.", "next": "Change the test so it fails, then call done.", "audience": "agent" } }
```

- `audience: agent` means the agent follows the next action without relaying the refusal. It may still need to ask the
  owner for a decision or action. A handover refusal tells the agent to show the separate owner question.
- `audience: owner` means the refusal is for the owner. The agent relays it when it receives it.
- Refusals from the settings command are for the owner. The terminal's cancelled plan approval and terminal or
  dashboard stop refusals are also for the owner.
- A team-review refusal returned by the approval chat or the agent's `approve` action is for the owner. Other refusals
  are for the agent.

#### Rules for `done`: order of tool calls

- The core must not depend on the order of tool calls inside one model turn.
- A `done` that arrives before the step's work is on disk gets `not-ready`. The core never counts it as a skipped
  step.
- Where the harness allows it, the adapter delivers `done` after the other tool calls of the same turn have returned.
- `done` for a step that is already finished answers with the current open step. It is not an error.

#### Rules for `done`: tries and handover

A refusal that counts as a flail adds one to the open step's try count. At 3, the run hands over with question
`handover-<step>` and options `retry` and `stop`.

- The question text keeps each line of the last refusal's message and each line of its next action.
- The refusal's next action holds the question text unchanged.
- `retry` clears the count and gives the agent 3 more tries. The question says so.
- `stop` stops the run.

A plan-rules refusal can add no try. A **plan-rules refusal** is a `not-ready` refusal in `plan`, `questions` or
`plan-approval` that lists problems in the ticket or spec.

- A **problem fingerprint** is a problem line's file and message, without its line number.
- The refusal adds no try when none of its fingerprints was seen at this step since the last `retry`.
- At most 3 such refusals for each step add no try. Later ones count as usual.
- A refusal that adds no try still starts a new nudge count and is saved for the turn-end rule below.
- `retry` and a passed step clear the fingerprints and the free count.

An existing-tests hint refusal (§4, "Changed tests") adds no try when it names a test file that no earlier hint
refusal at this step named since the last `retry`. It has no limit of 3. A hint refusal that names only files seen
before counts as usual, so a planner that ignores the hint still reaches the handover. The pinning test is
`affected_tests_contract` in [`affected_tests_contract.rs`](../crates/adlc-conformance/tests/affected_tests_contract.rs).

The question text for a handover is for the owner. It holds no instructions for the agent and no word counts:

1. One short sentence: the step and why it stopped.
2. A Markdown list with one item for each problem and its fix, when the message and next action have the same number
   of lines and no fix repeats.
3. Otherwise, a list of the problems, then a list of each different fix once. One fix for a message of several lines,
   such as a program's output, keeps the message whole in a text block.
4. The choices as a list: `retry` and `stop`.

The agent's instruction to show the text and submit the reply comes before the question text, in the refusal's next
action.

The pinning tests are `plan_refusals_with_only_new_problems_add_no_try`, `a_problem_seen_on_another_line_is_not_new`
and `free_plan_refusals_stop_at_three_and_retry_resets_them` in [`planning.rs`](../crates/adlc-core/tests/planning.rs),
and `new_plan_problems_add_no_try_contract` in [`planning.rs`](../crates/adlc-conformance/tests/planning.rs).

A missing pack tool or an unavailable program (§11.1) refuses with code `setup`.

- A `setup` refusal leaves the step's try count unchanged.
- The core saves a separate setup refusal count per step.
- At 3, the core opens `handover-<step>`: fix the setup, then reply `retry` or `stop`.
- `retry` clears the setup count as well as the try count.

#### Rules for `done`: nudges

Each step gets at most three end-of-turn nudges, then the handover.

- A counted try, an owner's `retry`, or mutation progress starts a new nudge count for that step.
- Another hook can run at the same turn end, such as a Stop hook of a cloud environment that asks the agent to commit
  and push untracked files. In `plan`, `questions`, `plan-approval`, `premortem` and `test-first`, the nudge says
  that such a hook does not change the step's order. The agent commits only what the step's instruction or the reply
  of `done` names, does not push, and ends its turn.
- `turn_ended_nudges_again_after_progress` in [`adapter_ops.rs`](../crates/adlc-core/tests/adapter_ops.rs) checks the
  progress rule.

#### Rules for `done`: turn end with a saved refusal

The core saves the last counted refusal for the open step. The holder may end its turn with that refusal still current.
If HEAD and the Git-visible working tree are unchanged since the last observation, the turn adds one try.

- That try has the same message and next action as the saved refusal.
- If the checkout changed, or the core cannot compare it, the turn only follows the usual nudge rules.
- In that case the core saves the new observation for the next turn.
- Below the limit, the core sends a nudge.
- At the limit, the core opens the same handover question as `done`. It nudges the agent to call `next`, or lets eval
  settle the question.

What clears the saved refusal:

- Another `done` replaces or clears it.
- An owner answer clears it.
- A new step clears it.

These turns add no try:

- scheduled wakes, except one that finds the holder's own dispatch record expired (see the running planner or builder
  rules below);
- builder turns, even while the builder holds the run;
- turns from sessions that do not hold the run.

Refreshing plan approval with `next` or `done` does not clear a handover.

#### Rules for `done`: turn end with spent nudges

When the holder ends a turn at a step whose three nudges are spent, the core opens `handover-<step>`. Its options are
`retry` and `stop`. The core nudges the agent to call `next`.

This happens only when all of these hold:

- the run waits for the agent;
- no questions are open;
- no owner confirmation is pending;
- no planner or builder that this session's own dispatch record names for the open step is running;
- no subagent that this session dispatched for the open step is outstanding (see "a dispatched subagent of any role"
  below).

A builder that holds the run opens it the same way. A dispatch record of another session does not hold it back.

While this session's own record for the open step is running, the spent-nudge turn end stays silent. Its reply
carries `wakeAfterMs` until the record expires, with the same delay as for a running planner or builder below. The wake
after expiry opens the handover. So a child that never reports a turn end cannot keep the run silent.

A review-like step (`review` or `second-opinion`) waits for a verifier that the core does not track. So its handover
waits for more turn ends:

- After the three nudges, each turn end that meets the conditions above stays silent and adds one to the step's nudge
  count. `REVIEW_TURN_LIMIT` in [`adapter.rs`](../crates/adlc-core/src/engine/adapter.rs) is 10.
- The next turn end after those 10 silent turn ends opens `handover-<step>`. Its text says that the agent ended 14
  turns at the step without progress and that a verifier may still be running.
- Progress starts a new count, as for every nudge count.
- The options stay `retry` and `stop`. A `retry` grants no review round.

Other rules:

- Opening the handover adds no try.
- A saved counted refusal that sees the checkout change keeps the turn silent, as in the saved-refusal rule above.
- Scheduled wakes, other sessions and eval runs never open it. The exception is a wake that finds the holder's own
  dispatch record expired. It is handled as an unscheduled turn end.
- An open handover question stops a repeat until the owner answers it.
- `retry` starts a new nudge count.
- When the holder's own dispatch record for the open step is expired in the one read of the record that this turn
  uses, the question has different text. It is a short sentence about the step, a sentence saying that the planner or
  builder for the step made no tool call for 10 minutes and may still be running, and the two choices on their own
  lines. Every line is at most 120 characters. `retry` gives the agent 3 more reminders, and the next packet can offer
  to dispatch that role again. `stop` ends the run, and the core does not stop a child that is still running. The
  options are still `retry` and `stop`. Without such a record the question separates the stopped step and the choices
  into two paragraphs. The answer rules and the dispatch record stay the same.
- A handover that a saved counted refusal opens at a turn end (§7.2, turn end with a saved refusal) keeps its usual
  text. When the same condition holds, a note follows it. The note has short lines. It says that the child may still be
  running, that a `retry` reply lets the next packet offer to dispatch that role again, and that a `stop` reply ends the
  run but the core does not stop a child that is still running. The usual text of that handover can have long lines.
- [`dispatch_in_flight.rs`](../crates/adlc-core/tests/dispatch_in_flight.rs) pins both texts, in
  `expired_wake_handover_tells_the_owner_the_child_may_still_be_running`,
  `every_line_of_the_expired_spent_nudge_question_is_short` and
  `a_counted_refusal_handover_warns_only_for_a_matching_expired_record`.

A failed away take at an unscheduled turn end with spent nudges opens `handover-<step>` once.

- The question text names the step and keeps the away failure's message and next action, as for `done`.
- The planning questions stay open. The owner's own answer to them still works.
- While that handover is open, later turn ends stay silent. `retry` starts a new nudge count.
- `spent_away_failure_opens_one_owner_handover` in [`adapter_ops.rs`](../crates/adlc-core/tests/adapter_ops.rs) pins
  this.

Two failures also refuse the owner's answer, because answering is not safe:

- A step-table binding failure (`table-mismatch`). Answering under another step table is not safe. A run that the
  core moves to the binary's step table (§13) has no binding failure.
- An existing-work failure (`check_existing_work`). Answering under a disagreeing existing-work claim is not safe.

Each refusal names one repair step that the owner can take.

- An existing-work failure asks the owner to stop the run with `confirm` `stop`, archive its folder and start a new
  run.
- A `table-mismatch` may name a saved table that this binary cannot select. The selectable tables are `builtin`,
  `planning`, `signals-fixture`, `stubs` and `build-steps`.
- For that case, the refusal gives the same stop, archive and restart step. It does not name the unknown table. It
  never guesses the run's steps.
- A saved table can have a selectable name but different steps, such as an older `builtin`. The refusal still names
  that table and the original binary.
- Not built yet: a stop, archive and restart step for a saved table with a selectable name but different steps.

The owner's `stop` confirmation does not run the binding or existing-work checks. Like every confirmation, it needs
away answers off. Its `confirmation-away` refusal says so.

#### Rules for `done`: a running planner or builder

Harnesses may run subagents in the background. The holder's turn then ends while its planner or builder still works.

A planner or builder may be running that the holder dispatched for the open step with its own subagent call. While it
runs:

- the holder's turn end adds no try, spends no nudge and keeps the saved refusal;
- the reply carries `wakeAfterMs` until the dispatch record expires, after 10 minutes without a child tool call. The
  delay is the time left plus one second, and never more than the 10 minute timeout plus one second. A record that
  claims a later time than now, after a clock change, gets that same upper delay. This changes neither when the
  record expires nor whether the child counts as running.

A child's tool call can refresh the record after the wake was set. A scheduled wake that finds the record still running
stays silent: it adds no nudge, try, count or dispatch. If the run waits for the agent, and the record is the
session's own for the open step, the reply carries a new `wakeAfterMs` for the refreshed expiry. Otherwise it carries
none. The core classifies the record once, from one read and one clock reading, so a record is never both running and
expired.

A scheduled wake after expiry nudges as an unscheduled turn end would. An expired record does not prove that the child
stopped, so that nudge, and each unscheduled nudge while the record stays expired, says the child may still be
running. The core does not dispatch on its own. It never starts a second child from expiry.

For the holder's `done`, a `not-ready` or refused step-check result adds no try for the first 10 in a row. The limit is
`WAIT_LIMIT`, the same limit as for verifier waits below.

- The next action starts with "The <role> for <step> may still be running. If it is, wait for it to return, then call
  done. If it has returned, act on the refusal:". The step's own next action follows. Some harnesses report no child
  turn end, so the core does not claim that the child still runs or that it has not returned.
- Further results count.

These count as before:

- a `done` from any other session;
- refusals counted before the step check, such as plan-file hygiene and repeated out-of-scope changes.

Other rules:

- A refused `done` tracks the step's dispatch again, unless a running or expired record exists. So a child that the
  holder resumes counts as running.
- A `usage` report that carries a `dispatch` binds its child at once. The exception is a session whose turn already
  ended while no child was bound.

The pinning tests are in [`dispatch_in_flight.rs`](../crates/adlc-core/tests/dispatch_in_flight.rs) and
`running_child_turn_end_contract` in [`planning.rs`](../crates/adlc-conformance/tests/planning.rs).

#### Rules for `done`: a dispatched subagent of any role

A harness can run a subagent in the background, even when the agent asks it not to. The holder's turn then ends while
the subagent works. A turn end of that kind is not a reminder.

The core keeps a wait record apart from run state, in `dispatch-wait.json` in the run folder. It covers every role:

- Each packet with a `dispatch` records the offer: the step, the role and the holder. The same offer keeps its record.
- The holder's first allowed `task` or `subagent` call after the offer issues the dispatch and starts the wait.
- A change of open step clears the record.

The dispatch is outstanding at a turn end of the holder when all of these hold:

- the run waits for the agent, and the record is the holder's own for the open step;
- less than 30 minutes passed since the dispatch call (`WAIT_LIMIT_MS` in
  [`dispatch_wait.rs`](../crates/adlc-core/src/dispatch_wait.rs));
- the step's output file is not there yet, when the step names one (see the table below);
- no other session reported a turn end since the dispatch call;
- no planner or builder dispatch record exists. While one exists, the rules for a running planner or builder apply.

How each step with a dispatch sees the return:

| Steps | Output check |
|---|---|
| `premortem` | `.adlc/changes/<run>/premortem.json` exists |
| `plan`, `questions`, `plan-approval` | None: the 30-minute limit only |
| `test-first`, `build`, `mutation` | None: the 30-minute limit only |
| `review`, `second-opinion` | None: the 30-minute limit only |

For every step, another session's turn end and a change of open step also end the wait.

`output_for` in [`dispatch_wait.rs`](../crates/adlc-core/src/dispatch_wait.rs) holds the output checks.

While the dispatch is outstanding, a turn end of the holder adds no try and spends no reminder:

- The first such turn end nudges with `A subagent you dispatched is still working; wait for it, then call done.`
- Later turn ends stay silent. So a harness that answers a nudge with a new turn does not loop.
- The reply carries `wakeAfterMs`: the time left until the 30-minute limit, plus one second. A scheduled wake before
  the limit stays silent and sets the timer again.

The dispatch returns when its output file appears, or when another session reports a turn end. The holder's next turn
end then clears the record and starts a new reminder count for the step.

A subagent that never returns still reaches the owner:

- After the 30-minute limit, the holder's turn ends count again. The count does not restart at the limit.
- A scheduled wake after the limit is handled as an unscheduled turn end.
- After the usual three reminders, the next turn end opens `handover-<step>`.

The pinning tests are in [`dispatch_wait.rs`](../crates/adlc-core/tests/dispatch_wait.rs) and the conformance vector
`serve.turn-ended-waits-for-a-dispatched-subagent` in
[`serve.jsonl`](../conformance/vectors/adapter/serve.jsonl).

#### Rules for `done`: mutation progress

- A mutation `not-ready` that resumes the same cache key and finishes more mutants (§6) adds no try. It keeps any
  earlier count.
- Other `not-ready` results count as before.

The pinning tests are `progressing_not_ready_does_not_count_a_try` and `progress_keeps_an_earlier_count` in
[`engine.rs`](../crates/adlc-core/src/engine.rs).

#### Rules for `done`: failed publication

A failed publication counts a try on every `done` path that would repeat the same result:

- a review-like `not-ready` result;
- a terminal review question;
- a pass that waits for a pending review;
- a step's pass.

Rules:

- The try counts as it would if publication had succeeded.
- The refusal keeps the publication failure's code, message and next action.
- After a review-like `not-ready` result, the refusal message continues with the review's own message.
- A pass clears its try count only after publication succeeds.
- A review step that moves on and then fails to publish adds no try. The core keeps its new state.
- That answer is the step packet with the next dispatch. Its `notice` names the publication failure.
- The next review result publishes again and counts as above. So a lasting push failure still reaches the owner.

#### Rules for `done`: waiting for the verifier

In `review` and `second-opinion`, `done` with no verdict file on disk answers with the step packet and the verifier
dispatch again.

- The instruction says to wait if the verifier is still running.
- A builder gets the hand-back packet without a dispatch.
- A verdict file unchanged since the dispatch gets `not-ready`.
- The agent then waits for the verifier. If the verifier ended without writing, the agent calls `next` to see its
  dispatch again.
- The refusal tells a session that cannot dispatch to return to the agent.

The wait is bounded:

- The first 10 consecutive waits (`WAIT_LIMIT`) add no tries. They keep the earlier try and nudge counts.
- Each further wait refuses and spends a normal try.
- A non-waiting `done`, a step change, or an owner's `retry` resets the wait count.
- Calling `next` or dispatching the verifier again does not reset it.

The pinning tests are `a_running_verifier_does_not_spend_tries`, `a_waiting_verifier_keeps_an_earlier_count`,
`a_stale_verdict_refuses_without_a_try`, `a_builder_done_while_the_verifier_runs_hands_back_without_a_try`, and
`waits_past_the_limit_count_as_tries` in [`review.rs`](../crates/adlc-core/tests/review.rs). They also include
`second_opinion_waits_for_a_new_verdict_each_round` and `second_opinion_waits_without_redispatching_a_running_verifier`
in [`second_opinion.rs`](../crates/adlc-core/tests/second_opinion.rs).

#### Rules for `done`: planning steps

In `plan`, `questions` and `plan-approval`, `done` does these in order:

1. It runs the step check.
2. It updates and seals the ticket's run fields.
3. It saves signals.
4. It requires `.adlc/changes/<run>/` to be clean.

The step check refuses once with all the problems it finds: `ticket.json` problems, `spec.md` structure problems, then
readability problems. The core runs the other `spec.md` checks only when the structure is valid.

- The refusal shows each next action once.
- The refusal lists at most 20 problems and counts the rest.
- A problem about an unknown `ticket.json` field names the fields allowed at that place.

A dirty folder refuses `uncommitted-changes` and leaves the step open.

- The first such refusal at a step adds no try.
- A repeat with the same message adds a try and hands over at the normal limit. This holds even if HEAD moved, or an
  end-of-turn try counted the same refusal.
- A different dirty message starts a new free refusal.
- The handover keeps the dirty message and its next action.

These clear the saved dirty message:

- a clean run-folder check;
- an owner's `retry`;
- a counted try with a different message at that step.

Refusals that leave run state unchanged do not clear it. An example is unreadable signals.

The next action names `git add -- .adlc/changes/<run>` and
`git commit -m "chore(plan): update plan files" -- .adlc/changes/<run>`. The commit message follows Conventional
Commits. The agent runs them separately from the repository root, then calls `done` again. When the ticket is frozen at approval,
the next action instead asks the owner to commit only `spec.md` and restore any other changed files.

Ticket bytes:

- Repeating `done` produces the same ticket and signals bytes.
- The core rewrites `ticket.json` only when a run field differs in value from its own.
- Equal values keep the planner's bytes, and the core seals those bytes.
- The brief's ticket shape holds the core's current run fields.

The commit flow for a new plan:

1. The planner returns without committing.
2. The agent calls `done`.
3. On `uncommitted-changes`, the agent commits the resulting files.
4. The agent calls `done` again.

This lets the agent make one initial plan commit, even when the core updates run fields.

- The workflow never amends a pushed or unrelated commit.
- A later owner decision or plan revision may need its own commit.
- A committed draft that keeps the supplied fields can still pass on its first `done`.

The pinning tests are `planning_dirty_repeats_handover_and_retry`, `planning_dirty_different_message_is_free`,
`planning_dirty_counted_try_resets_marker`, `planning_dirty_normal_commit_then_pass_is_free`,
`planning_dirty_early_refusal_keeps_marker`, `planning_dirty_pass_clears_marker`,
`planning_dirty_questions_and_approval_count_repeats`, `planning_dirty_review_turn_ended_keeps_repeat`,
`planning_dirty_review_clean_before_test_command_question`, `planning_dirty_review_skip_worktree_repeat_counts` and
`planning_dirty_review_same_paths_after_commit_counts` in
[`commit_plan_files.rs`](../crates/adlc-core/tests/commit_plan_files.rs). They also include
`planning_dirty_handover_contract` and `planning_dirty_turn_handover_contract` in
[`planning.rs`](../crates/adlc-conformance/tests/planning.rs).

#### Rules for `done`: extra plan files

At `done` for any planning step, and before refreshing plan approval on `next`, the core refuses `plan-extra-files`
for:

- files not in [`run_data::listed`](../crates/adlc-evidence/src/run_data.rs);
- `decision-record.json`, which only the core writes (see "The decision record");
- symlinks and other non-regular artifacts.

Rules:

- The refusal lists the paths, including ignored and nested files. The core does not follow symlinks.
- The next action keeps the three planning documents.
- The next action points checks to existing unit tests, repository scripts or tracked files.
- The core refuses duplicate object keys at any depth in `ticket.json`, before it accepts or seals the draft.

Who commits:

- The agent commits the planning files.
- The core commits the test command, when it asked the owner for it.
- The core commits a safe start ignore repair.

The approval digest covers the spec's covered sections, the decision answers, the `tests` field and the `existingWork`
binding in §4. It does not cover HEAD or ordinary run fields. So the planning commit does not void approval.

#### Rules for `done`: dirty working tree

`uncommitted-changes` refuses a checked-step or closing statement from a dirty working tree. A leftover mutant does
not reach this check: `done` recovers it first, or refuses `mutant-leftover`. See "Mutation: restoring the source".

- Its message lists up to five changed paths and the remaining count.
- Its next action is "Commit or remove these changes, then retry done."
- For hidden index flags, the next action instead names clearing skip-worktree and assume-unchanged on the listed
  paths.

#### Rules for `done`: changes outside the commit guard

In `test-first` and `mutation`, a changed path may lie outside what the commit guard lets the step commit. The refusal
then lists those paths.

The next action tells the agent to:

- remove any of these changes that it made, and retry;
- if `done` creates them again, tell the owner to stop the run, commit the files or add them to a committed
  `.gitignore` on the base branch, and start again.

Counting:

- The first such refusal adds no try.
- An identical repeat adds a try and hands over at the normal limit, as for the planning steps above. This holds even
  if the agent removed the files in between.
- The handover asks the owner to reply `retry` if the agent made the changes.
- Otherwise the handover asks the owner to fix the files on the base branch and reply `stop`, because `retry` will
  not help.

These clear the saved message:

- the clean check after the step's check passes;
- the step changes;
- the owner answers.

Local excludes still do not hide untracked paths. This rule does not change the freeze or the commit scope. A file
that a check creates at a path that a pack declares in `checkOutputs` does not reach this check: the core removes it
after the check (§11.1, "Check outputs").
### 7.3 Modes of the binary

| Mode | Use |
|---|---|
| `adlc-next serve` | Long-lived, JSON Lines on stdin and stdout, for harnesses with in-process plugins (OpenCode) |
| `adlc-next hook <event>` | One shot, JSON on stdin, for harnesses that run hooks as shell commands (Claude Code, §8) |
| `adlc-next mcp` | Long-lived MCP server on stdin and stdout, which Claude Code starts. It offers the `adlc_next` tool (§8) |
| `adlc-next verify` | The pull request gate, in CI |
| `adlc-next doctor` | Checks and repairs what the core needs on a machine, respects the disabled state, lists model choices, and names the signing-key limit of §8 |
| `adlc-next update` | Replaces the binary with a release or a branch build, then runs `doctor`. Reserved for the owner's terminal or the core's confirmation page (§7.1) |
| `adlc-next disable` | Removes the OpenCode integration and the Claude Code hooks, and records the disabled state (§7.1) |
| `adlc-next enable` | Reinstalls and enables the OpenCode integration and the Claude Code hooks (§7.1) |
| `adlc-next uninstall` | Removes the integration and disabled marker, and offers to remove the binary on a terminal (§7.1) |
| `adlc-next report` | Prints a scrubbed report bundle without writing anything |

`verify --chain` and full `verify` both accept the valueless `--allow-eval` flag (§7.5, §10). Without it, eval
evidence exits 1 in warn mode and in enforce mode.

#### `verify --chain`

`adlc-next verify --chain <ticket> [--mode warn|enforce] [--repo owner/name]` checks the links and signatures of one
chain.

- It reads signing settings from `.adlc/config.json` in the working tree, not from the trusted base branch.
- It prints a JSON signature report on stdout first. The local usage check (below) runs after the report.
- In warn mode, it exits 0 unless the local usage check fails.
- In enforce mode, it also exits 1 unless every statement is certified.
- The chain must end with a closing statement, `certificate` or `minimal`. Otherwise the report's summary is
  `incomplete`, and stderr says so. An empty chain is also `incomplete`.
- In enforce mode, an `incomplete` summary exits 1, also for an eval chain with `--allow-eval`.
- An error that prevents a report exits 1 in both modes and names the next action. Examples are bad settings, a
  missing token and a host error. It never turns a failed verification request into a certified report.

Not built yet: `verify --chain` does not require an owner's plan approval with the current covered-text digest. That
check belongs to the full gate.

The local usage check compares each `usage` entry in the verified chain with the blob in the run's local evidence ref.

- A digest is `sha256:` followed by 64 lowercase hexadecimal characters. A malformed digest exits 1, even when the
  local evidence ref is absent.
- When the local evidence ref is present, it must name a commit whose tree holds only a `sha256` tree. That tree must
  hold only regular blobs, each named by 64 lowercase hexadecimal characters.
- An invalid ref or tree, or a missing or mismatched usage blob, exits 1 in both modes and names the next action.
- A usage blob is a blob whose JSON has the schema `adlc.usage/1`. A usage blob on the ref that no `usage` entry
  names is unreferenced. A removed closing statement leaves its usage blob behind.
- Each unreferenced usage blob is reported on stderr. It exits 1 in enforce mode. In warn mode the exit code is
  unchanged, because a failed close can also leave one.
- The check reads blobs up to 1 MiB only. A larger blob is not a usage blob.
- The check never fetches or writes evidence. The gate does not check usage blobs.
- The signature report on stdout does not change.

The usage check reports one of these results:

| Case | Report | Exit code |
|---|---|---|
| The local evidence ref is absent | `usage: not checked (no local evidence ref)`, on stderr | Unchanged |
| All usage blobs match | `usage: checked` | Unchanged |
| The chain has no usage entries | `usage: no entries` | Unchanged |
| A usage blob is unreferenced | `usage: unreferenced blob sha256:<hex>`, one line for each | 1 in enforce mode |

#### Trusted programs

An inspection program must come from an absolute PATH folder. That folder must be outside every checkout that encloses
the canonical repository path or the working folder.

An ancestor counts as a checkout when it has:

- a `.git` entry of any kind, or
- a bare layout: a `HEAD` file and an `objects/` folder.

The lookup applies these rules:

- A PATH folder counts as inside a checkout when any of its ancestors, after resolving links, is inside one.
- The lookup checks the resolved executable again after resolving links.
- Path comparisons ignore case on macOS and Windows.
- On Unix, the lookup also checks write access and ownership. Off Unix, it checks program location only.
- On Unix, the file and each ancestor must be owned by the current user or root. Only the owner may write to them. A
  sticky parent folder may have other writers.
- On macOS, the `admin` group (gid 80) may also write. Its members can run `sudo` by default, so this access is no
  wider than root's. Homebrew gives its folders to this group.
- On Linux, the current user's private group may also write. Homebrew on Linux gives its folders to the user's primary
  group. A group counts as private only when all of these are true:
  - `/etc/nsswitch.conf` lists only `files` and `systemd` as sources for `passwd`, `group` and `initgroups`.
    `[STATUS=action]` items are ignored. A missing, repeated or unreadable line refuses.
  - With `systemd`, every userdb record folder is empty or missing, and `/run/systemd/userdb` holds only
    `io.systemd.DynamicUser`, `io.systemd.Machine`, `io.systemd.Multiplexer` and `io.systemd.NameServiceSwitch`.
  - In `/etc/passwd`, the user's first entry has the group as its primary group. No other account has it, except root.
  - In `/etc/group`, an entry with the group's id has the user's name. No entry with that id lists a member other
    than the user or root. NIS `+` and `-` lines refuse.
- Off Unix, `verify` prints a note on stderr that the write-access check is Unix-only. Warn and enforce both stay
  available.
- The lookup skips an excluded PATH folder. That is not a reason to refuse when another trusted program is available.
- When the lookup finds no trusted program, it names each excluded folder that holds the program, with its checkout
  root.

The core refuses on a lookup failure:

- When `start` or `done` reads the run base or its config, a lookup failure refuses `trusted-git`. The refusal keeps
  the lookup's message and next action.
- A lookup failure inside the diff reader refuses `signals-diff`.

#### Git links

For each enclosing `.git` entry, the lookup finds the git folder without running git:

- For a `.git` file, the git folder is its `gitdir:` target.
- For a `.git` folder or link, the git folder is that folder itself.

In both cases, the lookup then reads the optional `commondir` file in the git folder. For a real `.git` folder that is
not a link, these failures mean no `commondir`:

- a missing or permission-denied `commondir` read;
- a failed folder canonicalisation.

The folder stays excluded. For `.git` files and links, the same failures fail closed.

These also count as checkouts that enclose the repository:

- the git folder of a linked worktree;
- the shared git folder;
- the checkouts that enclose the shared folder, including the main worktree and the superproject of a submodule;
- the checkout of each linked worktree of the shared folder.

A git-new-workdir checkout has a `.git` folder without `commondir`, whose `objects`, `refs` or `config` is a link. The
lookup follows the first such link. The folder that holds its target counts as the shared git folder. A link that
cannot be followed refuses.

To find the linked worktrees, the lookup reads `worktrees/*/gitdir` in each shared git folder:

- Each `gitdir` file names the `.git` file of a checkout. The folder that holds that file counts as a checkout.
- A missing `worktrees` folder, a missing `gitdir` file or a missing checkout is skipped. `git worktree prune` removes
  such entries.
- An unreadable `worktrees` folder or `gitdir` file refuses. So does an empty `gitdir` file. The refusal names
  `git worktree repair` or `git worktree prune`.

The lookup refuses when a `.git` file or link cannot be followed. This covers an unreadable or malformed git link and
a missing target. The refusal names one repair:

- `git worktree repair` from the main checkout, for a worktree;
- `git submodule update --init`, for a submodule;
- removal of the stale `.git` entry.

A broken shared-folder link names `git worktree repair` or `git worktree prune`.

#### Clone config in working-tree readers

A working-tree reader runs git on the files in the working tree. Each one uses trusted git and blanks every filter
driver named by clone config. Clone config includes included files and worktree config.

| Reader | Code | What it reads |
|---|---|---|
| Clean check | [`statements.rs`](../crates/adlc-core/src/statements.rs) | The working-tree status before a statement |
| Ignore baseline | [`ignore_baseline.rs`](../crates/adlc-core/src/ignore_baseline.rs) | Files that ignore rules hide |
| Signal diff | [`diff.rs`](../crates/adlc-signals/src/diff.rs) | The change since the run base |
| Evidence readers | [`git.rs`](../crates/adlc-evidence/src/git.rs), [`flagged.rs`](../crates/adlc-evidence/src/flagged.rs) | Untracked files and flagged paths |
| Review snapshot | [`snapshot.rs`](../crates/adlc-review/src/snapshot.rs) | All working-tree files, through `git add -A` into a temporary index |
| Change pack | [`changes.rs`](../crates/adlc-packs/src/changes.rs) | Changed files, visible paths and the checkout fingerprint |

The readers apply these rules:

- For each filter driver, `clean`, `smudge` and `process` become empty, and `required` becomes false.
- Each working-tree reader scans the driver names once and reuses its commands.
- The scan uses trusted git and runs no clone program.
- Working-tree readers also disable config-defined hooks (`hook.<name>`), hook files and `core.fsmonitor`.
- The clean check and the review snapshot pin the stat settings. They take `core.autocrlf` from the person's system or
  global config, not from clone config.
- The signal diff, the review snapshot and the change pack's visible paths ignore a `core.excludesFile` from clone
  config.
- The signal diff also ignores `.git/info/exclude`. Only committed `.gitignore` files in the base hide its untracked
  files. For the review snapshot and the change pack, `.git/info/exclude` still applies.
- The signal diff keeps the raw hash of each settled tracked file in memory, keyed by the file's stat fields. A
  settled file has change and modified times at least two seconds before the read. On Windows it hashes every file.
- The signal diff reads a symlink target as raw bytes.
- A failed config scan refuses with a config repair action.
- Object and ref reads run no filter programs, so they do not scan. Building their command never executes git. Spawn
  errors surface when the caller runs the command.
- The review snapshot's commit and retention ref use trusted git for evidence writes (§9.3).
- Publication also uses trusted git and its filtered PATH. Its separate rules keep the owner's credentials (§9.3).

#### Repository discovery

Each request first finds its repository in [`git.rs`](../crates/adlc-core/src/git.rs):

- The top folder is the nearest folder, from the working folder upward, that has a `.git` entry.
- Git comes from the trusted lookup. It runs with `GIT_WORK_TREE` set to the top folder, so a `core.worktree` in clone
  config does not move it.
- Git then reads the shared git folder and the current branch.
- A working folder outside a clone, or inside the git folder, refuses `no-repo`.

#### Known limits

- With `--separate-git-dir`, nothing on disk points back to the main checkout. Git itself lists the git folder as
  the main worktree.
- With `core.worktree`, the link back is in repository config. The lookup does not parse repository config, because
  of `include` and `includeIf`. Telling bare clones apart (`core.bare`) would need the same config parsing.
- Unrelated clones elsewhere on disk remain possible PATH folders. So do other git-new-workdir checkouts of the same
  shared git folder, because nothing in the shared folder points to them.
- A checkout that encloses the repository also excludes every tool under it. Examples are a dotfiles clone at the
  home folder (`~/.local/bin`, `~/.cargo/bin`, `~/.nix-profile/bin`) or a Homebrew tap under `/opt/homebrew`. This
  fails closed. The refusal names the folder and the checkout.
- Windows checks location only, not who can write to the executable.
- The Linux private-group check reads account files only. It cannot read `/etc/gshadow`, so a group password or a
  `gshadow` member list is not seen. Root can also add a group to a process directly, for example with systemd's
  `SupplementaryGroups=`. The lookup trusts root, so it trusts that choice too.
- Account sources other than `files` and `systemd`, such as `sss`, `ldap` or `compat`, make the Linux check refuse.
  Those users set `ADLC_NEXT_GH` or install `gh` in a folder only they or root can write.

#### Requests and replies

Every request carries an `id` and the harness session id. Every final reply carries the same `id` and `ok`.

For an unknown or missing `op`, the refusal's `next` lists every op, including `command` and `turn-ended`.

#### Reply limits

The adapter sends `"replyBudget": true` on each request. An operation that reaches a model call or a long check may
then send one work frame after preflight, before its final reply. A work frame is a line with the same `id` and
`replyTimeoutMs`.

- Short operations send only the final reply.
- Requests without `replyBudget` get only the final reply.
- A `done` that finds the machine-wide lock of §13 busy sends its one work frame before the check. The frame adds
  `waitsFor`, a text that says what the run may wait for. Its `replyTimeoutMs` adds the 30-minute wait limit to the
  step's limit.

The adapter also sends `"replyPhases": true`. Only `start` with both flags sends the phased limits of §7.2. Each of
its work frames carries `"stage": "git"`, `"issue"` or `"judge"`.

- A staged work frame may follow another work frame.
- An unmarked work frame may appear only once. It cannot follow another work frame.
- Old adapters omit `replyPhases`. They get at most one unmarked work frame.
- An answer that resumes a start gets one unmarked combined window and no publication frame, even with `replyPhases`.
- Old cores ignore the flag and send unmarked frames.

Before publication to `origin`, `start` or `done` may send a publication frame. It has the same fields and
`"phase": "publication"`, without `stage`.

- No other operation may send this phase.
- No work frame and no second publication frame may follow a publication frame.

A line is invalid when it has:

- both a stage and a phase;
- an unknown stage;
- a stage or a phase without `replyTimeoutMs`.

The adapter starts a new timer for each valid limit. Only the oldest pending request runs a timer.

#### A missed reply limit

When the oldest request misses its limit, the adapter keeps the core. What it does next depends on the request:

- **`tool-before`**: the adapter rejects it and applies the outage rule of §8. The rejection says that the core is
  still running. It names the operation, a retry, `adlc-next doctor` and an OpenCode restart.
- **`done` or `turn-ended`**: the adapter waits for the actual reply or for the core to stop. So a late wake or nudge
  is not lost, and a successful `done` does not invite a retry. If the core stops, the error says to call `next`
  before retrying `done`.
- **`start` or `answer`**: the adapter rejects it, and the outcome is unknown. The request may still take effect. The
  rejection says so, tells the agent not to repeat the request, and names `status` as the next action. It does not
  offer a retry.
- **Any other request**: the adapter rejects it.

The core answers in order. So no other request runs a timer until the late reply arrives. While the adapter waits:

- A valid limit line for the late request starts a wait of that length.
- An invalid limit, or a line for another request, stops the core.
- Without a new limit, 60 s of silence after the missed limit stops the core.

When the core stops, the outage rule applies, as for any failed core. The error then says to call `status` before
retrying `start` or `answer`, and `next` before retrying `done`, `approve` or `confirm`.

A late reply still settles the adapter's own records, though the request was already rejected:

- A late `start` reply settles the saved request text by the rules of "The `command` reply" (§8).
- A late `start` reply that opens a run, or a late `answer` that resumes a start, records the run for undo reports.

### 7.4 Handoffs

The core decides every handoff. The main agent never chooses a model. A run uses a mid-strength main agent, subagents
for all planning and building. Not built yet: an advisor that the core calls.

**The main agent** is the session that the owner talks to. Its job is small:

- call the verbs;
- relay questions and answers;
- dispatch what the core names;
- do the work of a step when the core says so.

The main agent never writes code. It holds no workflow knowledge, so it does not need the strongest model. It runs at
**mid** strength.

| Role | Who runs it | Strength | Called through | For |
|---|---|---|---|---|
| Main agent | The owner's session | mid | The harness | Following steps and talking to the owner. It never plans or builds |
| `planner` | Subagent | frontier | The harness (it reads the repo) | The plan, for every change |
| `investigator` | Not built yet. Subagent | cheap | The harness | Finding files and facts for the planner or the builder |
| `builder` | Subagent | mid | The harness | `test-first` and `build`, for every change; one session from `test-first` through `mutation` when `behavior-change` is the only signal |
| `reviewer.<id>` | Direct calls in parallel with a key; fresh-context subagents one at a time without one | mid, from a model family other than the builder's, unless its model is pinned | A provider, or the harness | One review angle on a packet |
| `verifier` | Subagent | mid | The harness (it runs code) | Confirming or dismissing each finding |
| `fixer` | Subagent, fresh context | mid | The harness | Fixing confirmed findings |
| `second-opinion` | Direct call | frontier, from a third family where one is available | A provider | A whole-change review, by signal |
| `premortem` | Direct call with a key; a fresh-context subagent without one | cheap | A provider, or the harness | At most 3 spec ambiguities or failure causes, by signal |
| `approver` | Direct call | mid, from a model family other than the planner's | A provider | Approving or escalating a human gate decision that a person's grant opens (§7.2, "The model approver") |
| `judge` | Direct call | System One endpoint for signals and chat approval, else Jev when the gateway lists it, else cheap; a pinned judge wins | A provider | Typed judgments for signals and chat approval |
| `eval-owner` | Direct call, eval only | Model pinned in the startup eval config, no model fallback, at most the cheap call limit, no effort override | A provider | Answering planner questions from a packet; never configurable through repository roles or `debug provider` |
| `advisor` | Not built yet. Direct call | frontier | A provider, or the harness | Advice to the main agent; see below |

Not built yet: the advisor. **The advisor** is the one role that advises the main agent. It gets a short packet, returns advice only, and has no
tools. The core calls it, not the main agent, at these points:

- before `plan-approval`, to check the plan against the request, when an approval signal applies;
- when the flail counter trips, before the run hands over to the owner;
- when the owner is away and the personal `owner.away` setting allows a stand-in to answer a planning question.

The advisor call for an away owner uses the same `owner.away` setting and may answer "wait for the owner".

#### Rules for every handoff

- A handoff is a packet. The packet holds the brief, what may be written, the model and effort, and the shape of the
  result.
- The receiver starts with a fresh context and sees nothing else. The builder is the one exception:
  - it keeps its context from `test-first` into `build` when `behavior-change` is the run's only signal;
  - it keeps its context from `build` into `static-checks` and `mutation` in every run.
- The tests are frozen before `build`. Mutation and the `tests` reviewer check that the tests do not just follow the
  code.
- The receiver returns a short result, not a transcript. The core checks the result itself before the run moves on.
- A role that only reads a packet may run through a provider or through the harness. A role that reads or changes
  the repository runs through the harness.
- The approver never shares the planner's family. An unpinned approver moves to the next model of its strength from
  another family. A pinned approver in the planner's family, or no such model, means a person decides.
- An unpinned reviewer moves to another configured model family when it shares the builder's family. A pinned model
  stays. The run output and doctor then show an advisory note. When only one family is available, the statement says
  so.
- The family of a model is the text before the first `/` of its id. A model under a `models.virtualFamilies` prefix
  is its own family, named by its full id (§12). Every family comparison uses this rule, also for a model that the
  harness reports.
- The policy maps each role to a strength or a model. It may change any row of the table above.

#### Model fallback for packet-only roles

For packet-only roles resolved from a strength, the core walks the remaining models of that strength in order.

- It skips a model that the catalogue reports missing or non-language, when another candidate is listed. Otherwise
  it calls the resolved model.
- Reviewers prefer a family other than the builder's. `second-opinion` keeps its existing family rule.
- A fallback never moves to another strength.
- A pinned resolution never falls back.
- The judge keeps its preferred-attempt rule (see "The judge" below). Its fallback source makes at most one fallback
  call, and never after a timeout.

| Failure | Result |
|---|---|
| HTTP 400, 404, 408, 429 or 5xx, a transport failure, a bad reply | A fallback call, when the step budget holds one |
| A non-judge timeout | A fallback call, when the step budget holds one |
| HTTP 401 or 403, no key, a spend failure, a harness role, a timeout of the judge's fallback source | Handover, with no other call |

**The step budget** of a `review` or `second-opinion` step is one frontier call wall limit: the 600-second frontier
call limit plus 5 seconds. Each reviewer and the `second-opinion` call share this budget with all of their fallback
calls. The `done` reply limit for these steps uses the same budget.

- Before each fallback call, the core compares the time left in the step budget with the next model's call limit.
- A timeout falls back only when the time left in the step budget holds a full call of the next model.
- Another failure falls back under the same check. The core makes no fallback call when the check fails.
- After a failed fallback call, the core walks on to the next candidate under the same check.
- A call without a step budget makes at most one fallback call, and none after a timeout.
- A fallback-source judge applies the same check within its judge wall limit.

For example, a `mid` reviewer has a 180-second call limit and a 185-second wall limit:

- After one timeout, 420 seconds are left, so a second call fits.
- After a third timeout, 50 seconds are left, so the core hands over.
- A frontier `second-opinion` call that times out leaves no time for another call.

A role setting can change the candidates with `fallback` (§12):

| `fallback` | Candidates |
|---|---|
| Absent or `true` | The remaining models of the role's strength, as above |
| `false` | None. The core calls only the resolved model, also when the catalogue does not list it |
| A model id | Only that model, at the role's strength limits and effort. `second-opinion` skips it when it shares the builder's family |

The core records each switch in `log.jsonl` as a scrubbed `model-fallback` event. The event has `ts`, `role`, `from`,
`to` and a reason of at most 500 bytes. Spend records name each called model.

#### Model check at dispatch

The core checks the resolved model against the gateway catalogue at dispatch when all of these are true:

- `modelPerDispatch` is enabled.
- The dispatch is unpinned and has a mapped `model` and `gatewayModel`.
- The harness uses gateway naming, or it uses reported provider-prefix naming with a `modelBaseURL` that matched the
  core's gateway base when the report arrived.
- A gateway key is available.

Provider-prefix dispatches without a matching base make no check. Pinned roles make no check.

- If the model is missing or non-language, the core uses the first listed language candidate of the same strength.
  It keeps the reviewer family order and the role effort.
- If no candidate is listed, or discovery is unavailable, the core keeps the resolved model.
- Discovery has a two-second deadline from packet build.
- The core remembers a dispatch timeout for dispatches only. Other discovery can retry.
- The core caches discovery failures that happen within the caller's deadline.

When the model changes, the core:

- appends a scrubbed `Fallback: <to> (<from> not listed by the gateway catalogue).` to any existing dispatch note;
- records a scrubbed `model-fallback` event with the step, role, from, to and reason `not listed`;
- skips that event when the last such event for the same step and role has the same from and to.

If the core cannot save the event, it keeps the original dispatch. Verifier and fixer models can change at dispatch
time. The note and the log show the change.

#### The judge

A pinned judge uses the gateway. It skips the preferred model and the fallback.

Without any provider route, the judge for signals at `start` and `done` can run as a harness subagent instead (§5, "The judge
through the harness"). It reads only its packet and returns its typed answer, which the core checks.

For signals and chat approval, an unpinned judge uses the first of these that applies:

1. The System One endpoint, when both `ADLC_JUDGE_URL` and `ADLC_JUDGE_API_KEY` are set.
2. Jev, when the gateway lists it.
3. The resolved cheap model.

For the System One endpoint:

- The judge posts to `<base>/v1/systemone`, with no catalogue check.
- The base is HTTPS. It may end in `/v1` or `/v1/systemone`. The core strips that ending once.
- Loopback HTTP is for test fixtures only.
- `ADLC_JUDGE_MODEL` selects the endpoint model. It defaults to `jev-latest` when unset or empty.

For signals through the endpoint:

- The signal state holds the request, the files and the truncation flag.
- Each undecided signal gets a `noul` question.
- A probability below 0.20 means none. A probability of at least 0.70 means add. Any other value means unsure.
- An invalid signal answer falls back.
- A state over 32 KiB skips the endpoint and uses the cheap fallback.

For chat approval through the endpoint:

- The state is the prompt-and-answer JSON.
- One `approve` noul asks whether the answer clearly approves the plan without a change, condition, question or hedge.
- A probability of at least 0.90 approves. The note is always null.
- Invalid answers are unusable.

For chat approval, a failure or an unusable answer signs nothing, with no fallback call. Chat approval uses the first
model selected for the judge role. It never tries another model after a call.

For signals, the judge tries its preferred model at most once. That call has no effort override and the cheap call
limit.

- If the call fails or returns an unusable typed answer, the resolved cheap judge answers once through the gateway.
- If discovery reports that model missing or non-language, the judge uses the next available model of that strength,
  when one exists. Otherwise it calls the resolved model.
- A configured judge strength changes that fallback.
- When no preferred call is made, the resolved judge can use the strength fallback rule above.

Records and limits:

- The run log and spend records name the model that answered. A note from the preferred endpoint names its host.
- A billed but unusable reply keeps its own spend entry.
- If the core cannot save spend, it stops without another paid call.
- Gateway model discovery has a ten-second limit. The core caches its result, including a failure, per process and
  gateway base URL.

#### Spend lines

The core appends one line to `spend.jsonl` in the run folder for each billed model call. A line has `step`, `role`,
`model`, `family`, `tokens_in`, `tokens_out` and `cost_usd`.

A judgment check adds two fields to each of its lines, and no others:

| Field | Value |
|---|---|
| `check` | The check's id, such as `premortem` |
| `items` | How many items the reply raised, or `null` when the reply is unusable |

A spend line never holds the text of an item. `adlc-next stats` sums these lines per check (§7.1). The vectors in
[`spend-line.jsonl`](../conformance/vectors/run-state/spend-line.jsonl) pin the fields.

A judgment check that a harness subagent answers is not a billed call, and the core does not see its model, tokens or
cost. So that check appends one line for each accepted answer, with `model` and `family` set to `harness`,
`tokens_in` and `tokens_out` set to 0 and `cost_usd` set to `null`. `stats` then counts the run, and the check's cost
shows as a lower bound. The [stats vectors](../conformance/vectors/run-state/stats.jsonl) pin how `stats` counts it.

### 7.5 Eval mode

#### Turning eval mode on

Only the process that starts the core can enable eval mode. That process sets
`ADLC_NEXT_EVAL=<absolute path of config>`.

- The CLI reads the variable once, before it chooses a verb. `serve` inherits it.
- Unset or empty means off.
- An unusable config exits 2 before the core accepts a request. The core never falls back to a real run.
- No verb, serve op, request field or setting enables eval mode.
- The core ignores the `eval` field of a `start` request.
- Under Claude Code, the value must also be in Claude Code's launch environment (§8, "The launch environment under
  Claude Code").

#### The config

The config is strict JSON. It requires `"schema":"adlc.eval/1"`.

- The loader refuses unknown keys, also inside sections.
- A missing section means `stop`. The exception is `pullRequest`, whose default is `hold`.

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
| `questions` | `recommended`, `script`, `owner-model`, `stop`. `script` requires `answers`, a list of `{id, answer}` or `{contains, answer}`. `owner-model` requires `model` (a provider/model id, such as `acme/medium`) and a nonempty `brief`. |
| `planApproval` | `approve`, `stop` |
| `handover` | `retry` requires `retries`, an integer from 0 to 10; or `stop` |
| `designLoop` | `accept`, `stop` |
| `pullRequest` | `hold`, `open` |
| `notRun` | `continue`, `stop` |

In `questions`, `script` and `owner-model` both accept `otherwise: recommended | stop`. The default is `stop`.

#### Config and key files

`signing.key` is optional. When present, it names an unencrypted SSH private key. Without it, eval statements are
unsigned but still marked.

The config and the key must:

- be absolute paths to regular files, not symlinks;
- not traverse symlinks;
- sit in dedicated eval folders outside the repository and its git folders, and not in their ancestors.

The guard's eval-folder check is lexical. It refuses tool paths and command text that name either folder literally,
also after a literal folder change or quote removal (§8). It also refuses a recursive read whose root folder holds
either folder.
File contents are data, not path operands. This includes a `write` tool's content. The check is not a filesystem
access boundary.

#### Run records and checks

At start, the core writes `eval: true` in state and writes `eval.json` beside it. `eval.json` records the config
digest, the policy names and the eval key path. With a key, it also records:

- `key_digest`: the SHA-256 of the private key file;
- `public_key`: derived at process start.

Real runs have neither the eval mark nor `eval.json`. No later operation changes the mode of a run.

The core refuses when:

- the process and the run do not agree on eval mode, in either direction: `eval-mismatch`;
- the config bytes no longer match the startup digest: `eval-config-changed`;
- the key file changed: `eval-key-changed`.

Eval runs ignore `owner.away`. Eval processes and eval runs refuse owner confirmations. Eval runs also deny rendered
pages that wait for or request an answer, and count these as harness-question denials.

Signatures:

- Signing takes the key path from the process's `EvalMode`, never from `eval.json`.
- Approval lookup, run operations and `verify --chain` verify every configured-key eval commit. They use SSH
  allowed-signers with the public key that the process derived.
- When a key is configured, the core refuses unsigned commits.
- A signed eval run whose records lack the key digest and the public key must be restarted.
- A saved eval approval cannot bypass `planApproval: stop`.

#### Named issues

Eval runs never read a named issue. This keeps eval runs hermetic and reproducible. When the request names an issue
(§7.2, reading a named issue), an eval `start` does this:

- It does not call `gh` and does not write `issue.md`.
- It does not ask `named-issue`, also when the request is only the reference.
- Its `notice` says `Eval: issue <reference> was not read; the planner uses the request alone.` The reference is as the
  request names it, without the remote lookup.
- The planner brief starts with the same fact and tells the agent not to fetch the issue. `links.issue` in the
  ticket template is null.

#### Plan approval and pull requests

- The core refuses to start an eval run whose signals give it the minimal path. That path has no plan to approve.
- The core schedules `plan-approval` in every eval run with a `plan` step. It settles that step with the
  `planApproval` policy.
- Under `stop`, the run stops at `plan-approval`, instead of finishing with a chain that cannot verify.
- Eval runs ignore `planReview.team`, the repository's `planReview` section and `approval.express`. No team review
  opens and no express approval is written.
- `pullRequest: hold` ends the schedule after the certificate, without opening a pull request.
- `open` keeps the pull-request step.
- Both `pullRequest` policies override the personal `pullRequest.hold` setting.

#### Settling owner questions

Eval mode and the human gate policy (§7.2, "Policy answers") share one settlement loop,
[`settle.rs`](../crates/adlc-core/src/settle.rs). Eval answers are `by: eval`; policy answers are `by: policy`.

Before it replies, the core settles each open owner question. Deferred owner-model calls are the exception (see
"Owner-model answers" below). An answer can expose another question. The loop stops at 128 answers per request, and
reaching that limit stops the run terminally.

| Moment | Policy rule |
|---|---|
| `questions` (`D<n>`) | `recommended` takes the single recommended answer. A missing or invalid recommendation stops. `script` searches exact question ids first, then case-insensitive `contains` matches on the question text. The first match within each kind wins. A missing match or an answer outside the options uses `otherwise`. Its recommendation must also be valid, or the run stops. Free-text questions accept a string. `stop` ends the run. |
| `plan-approval` (`approval-…`) | `approve` runs the same plan and decision checks as owner approval, only when the process and the run are eval. `stop` ends the run. |
| `handover` (`handover-<step>`) | `retry` answers `retry`, or `another round` at a review rounds limit, up to `retries` times per step. Saved eval answers count across process restarts. These end the run: an exhausted budget (reason `retry-budget-exhausted`), a stop-only handover (reason `stop-only-handover`), policy `stop`. The policy never answers the owner-only review decisions `accept` and `restart`. |
| `design-loop` | `accept` maps to `accept`. `stop` ends the run. |
| `not-run` (`not-run-<step>`) | `continue` takes the offered continuation and writes an eval-marked `not-run-waiver` of the step's latest `not-run` statement, if it has one. `stop` ends the run. |
| `pull-request-merged`, unknown questions | Always stop, with reason `no-policy`. |

A policy that finds no valid answer for another moment stops with reason `no-valid-answer`.

Not built yet: the `design-loop` step. The core only parses its config and maps its question.

The core's `test-command` question uses the same `questions` policy. Suggestions do not limit free-text answers. If
the policy supplies no valid command, the eval run stops rather than wait for the owner.

After the policy answers the planner questions, the `questions` instruction says that the eval policy answered them.
It tells the agent not to ask a person and to dispatch the planner to link each answer.

A refusal during settlement stops the run with policy `error`. The reply to `next`, `done` or `answer` is then that
refusal, with `ok: false` and the `stopped` record. Any other policy stop replies with the stopped packet, with
`ok: true`.

#### Owner-model answers

For `owner-model`, a harness sets the questions section to:

```json
{"policy":"owner-model","model":"acme/medium","brief":"Keep the public output portable.","otherwise":"stop"}
```

The core calls the packet-only `eval-owner` role through the direct model-call path.

- The JSON packet holds `brief`, `request` and `question`. The question includes `id`, `text`, `options`,
  `recommended` and `reason`.
- The system text treats the packet as data, not instructions.
- The reply must be exactly `{"answer": string}`. The answer is one offered option, byte for byte, or nonempty free
  text when options are empty.
- Missing keys, extra keys, invalid answers, bad replies and failed calls use `otherwise`. A missing or invalid
  fallback recommendation stops the run.
- The log names the failure cause without copying provider output.
- Fallback answers still use policy `owner-model`.
- Model and brief come only from the startup config. They never come from repository config, request fields or the
  question.
- Calls use `GatewayProvider::from_env`.
- Usage lands in `spend.jsonl` under step and role `eval-owner`. This includes billed unusable replies.

Only `done` may make owner-model calls. `start`, `status`, `next` and adapter operations defer those questions. They
tell the agent to call `done`, without exposing an owner prompt. Internally the question stays open. Deferral is not an
intervention.

The core does not end a deferred run. If the agent never calls `done` again, the run waits. The harness time limit
ends it.

Limits on owner-model calls:

- Each `done` gets one owner-call deadline: 120 seconds from request entry. This includes the time spent checking the
  step.
- A call's limit is the smaller of 60 seconds and the time left. The same deadline caps curl's wall-clock backstop.
- If no time is left before a call starts, and no call failed in that settlement, the core defers the remaining
  questions. The reply tells the agent to call `done` again. The next `done` gets a new deadline.
- A call that the deadline cuts off uses `provider-call-failed`.
- After the first failed provider call, each remaining owner-model question in that settlement uses `otherwise` with
  the same cause. The core makes no other call.
- Bad provider replies and spend failures also disable further calls in that settlement.
- Invalid answer shapes or options still use `otherwise`.
- A serialized packet over 64 KiB uses `packet-too-large` and `otherwise`, before any provider call.

For owner-model runs, `eval.json` also pins `gateway_digest`. It is the SHA-256 of the run id, the eval config digest
and these startup inputs:

- the gateway URL, including the default;
- the credential environment value;
- the curl selection;
- `ADLC_JUDGE_URL` and `ADLC_JUDGE_MODEL`.

The run id is a per-run salt, so the same credential gives a different pin in each run. The judge key is not included.
The core never records raw credentials.

- Only `done` checks the pin, because only `done` can send. A process with different inputs refuses
  `eval-config-changed` before it sends anything.
- Other operations and `verify --chain` do not need the credential.
- Owner-model records without this pin, or with a pin from before the salt, must be restarted before `done`.

#### Provenance of simulated answers

- The `approve` agent action, terminal `approve` and `approve --chat` refuse in an eval process or on an eval run.
- `answer` refuses `eval-owner-answers` in eval runs. It cannot approve or impersonate the owner.
- Each simulated answer uses the shared owner-answer path with `by: eval`. Approval uses the engine-only approval
  path. The ticket keeps that provenance.
- No eval reply leaves a question waiting for the owner.
- This includes a scripted answer to the existing-work intent question. Its decision stays `by: eval`. A scripted
  `stop` records an eval stop, not an owner's stop.

#### Replies after settlement

When settlement changes state, a successful request rebuilds its packet or status reply from the settled state. The
rebuild covers instructions, dispatch, position and approval prompt.

- The reply keeps the request's own notice and merges the current eval notice.
- It drops the sentences of the request's notice that start with "Ask the owner". Settlement already handled that
  owner moment.
- It drops the eval notice from before settlement.

A refusal keeps its code, message and next action. It gains eval fields. On a stop, it also gains the eval-stopped
instruction. The log records that final reply.

A settlement failure stops the run terminally with `by: eval`, `policy: error` and that refusal as the reason. The core
logs `eval-stop`.

In eval, a `config` refusal that comes with a settlement saves the settled state and does not roll it back. So the core
does not repeat an owner moment that it already settled.

#### Signals without a judge key

An eval run without a provider key gets the conservative signals of §5, unless the adapter reports `judgeDispatch`.
A Done-when list in the request still leaves out `unclear-request` (§5, "A Done-when list without a judge"). The code
facts in scope decide `outside-dependency` (§5, "`outside-dependency`").
These signals often add `questions` and `plan-approval`. So read the results of keyless eval runs with this in mind,
and compare them only with runs that used the same judge route.

#### Unattended runs

For unattended runs, the harness forwards every tool call to `tool-before` as usual. The core settles its own prompts
by policy.

The core denies the harness `question` tool in every step of an open eval run, including child sessions.

- This also denies calls that use core-issued approval or settings prompts. Those prompts are for the owner to answer.
- The denial tells the agent to decide for itself or call `done`.
- The harness does not need its own eval rule for this tool.
- Real runs keep the usual behavior.

Two cases never reach a handover: a refusal that does not count as a try, and an agent that stops calling the core. So
the harness needs its own time limit. It reads the end of a run from `status`: `finished` or `stopped`. A `stopped`
status includes the `stopped` record.

#### Stops

A stop is terminal. The run has `status: stopped`, no open questions, and
`stopped: {by, moment, policy, question, reason}`.

- `by` is `eval`, or `owner` for an owner's stop.
- An eval stop logs `eval-stop`. Its packet says “The eval policy stopped this run at `<moment>`: `<reason>`.”
- Later `next` and `done` refuse `run-stopped`. The refusal names the eval policy, not the owner.

The owner stops an eval run with `adlc-next stop --run ID` in a terminal. `ADLC_NEXT_EVAL` must be set to that run's
original config. This stop records `by: owner`.

A stop without a terminal in an eval process refuses `person-stop-required`. `confirm` with kind `stop` refuses
`eval-confirm`, in the eval process and in a real process that sees an open eval run. Both refusals name this terminal
command as the next action. No other route stops an eval run.

#### Marks, logs and counts

Status, packets and dashboard rows carry `eval: true`. Recorded answers have `by: eval`.

- Each simulated answer logs `eval-answer` with its moment, policy, question, answer and `ts` (Unix milliseconds).
- Approval also records the statement commit.
- Replies carry a `notice` that names the simulated answers.
- After an eval stop, the `notice` is the stop sentence of the packet instead. It does not name earlier answers.

Eval state and status include `interventions`. It maps a moment or intervention type to a policy or outcome, and that
to a count. For example:
`{"questions":{"owner-model":2},"plan-approval":{"approve":1},"handover":{"retry":1}}`.

- Each simulated answer and each eval stop increments its own entry in the same state write.
- A simulated stop answer counts both the answer and the resulting stop.
- A handover stop under policy `retry` counts as `handover.stop`, apart from the granted retries in `handover.retry`.
- Repeated status reads do not increment counts.
- Answer, stop and question-denial log events include the current counts. Restarts keep the counts.
- Real runs omit the field.

For a denied `question` call:

- The guard increments `interventions["harness-question"]["deny"]` once per governing eval run.
- It logs `eval-question-denied`. It does not store the question text or advance the step.
- It does not wait for a busy run lock. It still denies the call and reports that it could not count it for that run.
- It does not count a run that closed after lookup.
- An invalid caller chain denies the call without counting it, because the guard cannot identify the governing runs.
  A loop or too many parent links makes a chain invalid.

The closing statement references an `eval-record` with the config digest, policy names and counts (§9.2).

#### Two layers of trust

The hard boundary is the evidence mark (§9.2–9.3). A forged eval chain still cannot pass a real gate. The guard is a
second, best-effort layer (§8). The guard is not a sandbox.

- The harness environment also reaches the agent shell. A CLI started there can act only on eval runs.
- The agent and the core share an operating-system user. A pre-existing script or an earlier process can read the key
  and forge an eval chain.
- The harness should score its own checks of the final tree, not only a certificate.
- Never put `--allow-eval` in a repository gate workflow.

The service pin detects environment overrides across CLI processes. It does not authenticate the remote service. It
does not pin executable bytes, proxy settings or TLS roots. The same user can replace those or edit `eval.json`.

Run the harness with trusted transport settings and an isolated environment. To keep the brief private from that user,
you still need an operating-system boundary.

See the [engine trust-path tests](../crates/adlc-core/tests/eval.rs).
## 8. The adapter

An adapter forwards requests and holds no logic. The one exception is the outage check in "When the core cannot
start" below. The adapter has these duties:

| Duty | Request to the core | The core answers |
|---|---|---|
| Expose the agent actions as one tool | `start`, `next`, `done`, `answer`, `approve`, `confirm` | A step packet, confirmation prompt or refusal |
| Ask before every tool call, subagents' calls included | `tool-before` with the tool name and its raw arguments | `allow` or `deny` with a reason and the next action |
| Report that a turn ended | `turn-ended` | A nudge text, or nothing |
| Report a session undo | `session-reverted` | A stop, a manual-stop notice, or nothing |
| Supply the command text | `command` | The text of `/adlc-next` |
| Forward completed questions and rendered pages | `adlc-next approve --chat` with the session, tool, arguments and result | Text that replaces the tool result, or `null` |
| Under Claude Code, forward each completed `AskUserQuestion` call | `adlc-next hook post-tool-use` with the hook input | Text for the agent, or nothing |

#### The `command` reply

- With empty or whitespace-only arguments, the text depends on the branch. When the branch has no run and qualifies
  as existing work (§7.1), the text tells the agent to call `start` with no request. Otherwise it tells the agent to
  call `next` to resume.
- A `command` reply includes `request` only when its arguments start a run here, or when it asks the owner where the
  request runs (§7.1, "The question"). It leaves `request` out for empty or
  whitespace-only arguments, for `bug-report`, for settings, and for a hand-off to a managed worktree (§7.1, "New work
  in a worktree").
- `request` keeps the arguments word for word. The core does not trim them.
- The adapter saves `request` per session, with a new request id for each `command` reply. It puts that text in the
  next `start` request, even when the agent omits the field.
- A `command` reply without `request` clears the session's saved text.
- A successful `start` or a `run-open` refusal uses up the saved text that the `start` carried. Any other refused
  `start` keeps it for a retry.
- The adapter matches by request id, not by text. So a late `start` reply uses up only the request it carried. A newer
  `command` request saved in the meantime stays for the next `start`. This holds for a repeated identical text too.

#### Session lookups

The OpenCode adapter reads the harness session to find its parent and its model. Each lookup waits at most 5 s.

- When a lookup on the tool-call path times out, the adapter denies the call. It sends nothing to the core, so a
  retry is safe. The error names a retry and an OpenCode restart.
- When the lookup for `start` or `next` times out, the adapter rejects the action before it sends it.
- A timed-out lookup for an undo check or a usage report skips that work. The normal tool-call check still runs.
- The adapter never stores a timed-out lookup as a session without a parent.

#### Capabilities

At `start`, the adapter reports the harness's **capabilities**: `toolHook`, `subagents`, `modelPerDispatch`,
`turnEnded`, `questions`, `notifications`, `commandExpansion`, `approvalPrompt`, `approvalPage`, `confirmPrompt`,
`usage`, `judgeDispatch`. An adapter may also report `nativeQuestion`.

- A run on a harness that lacks a capability still runs. The certificate lists what was missing.
- A policy can require capabilities where the gate enforces.
- The adapter does not report `innerToolHooks`. The Code Mode restriction of the planning steps stays in force. See
  "Session discovery in planning steps" below.

Some capabilities need more detail:

- `questions`: the harness has a `question` form that only the owner's client answers. The core then offers
  `questionPrompt` (§7.2).
- `notifications`: the adapter shows a reply's `notification` with the harness's own notifications. The OpenCode
  plugin API has no notifications. So the OpenCode adapter reports `false`, and the core notifies.
- `approvalPrompt`: see "Chat approval" below.
- `approvalPage`: the OpenCode adapter reports it only when a registered tool name ends in `openchamber_render`. The
  core then also offers `questionPage` (§7.2).
- `usage`: see "Usage reports" below.
- `nativeQuestion`: the harness has a native question tool that notifies the person, and a hook that gives each
  completed call to the core. The core then offers the `nativeQuestion` packet field (§7.2). See "Native owner
  questions" below.
- `judgeDispatch`: the agent runs a `judge-dispatch` refusal's dispatch and passes `judgeReplies` to `start` or `done`
  (§5). The OpenCode adapter reports it unless its plugin option `judgeDispatch` is `false`, and forwards
  `judgeReplies`.

#### The `harness` report

At `start` and `next`, the adapter may also report a top-level `harness` object. It is separate from the boolean
capabilities.

```json
{"harness":{"modelProvider":"bridge","modelBaseURL":"https://example.test/v1","modelNaming":"provider-prefix","agents":["general"],"defaultAgent":"general"}}
```

- `modelNaming` is `provider-prefix` or `gateway`.
  - `provider-prefix` gives `<modelProvider>/<gatewayModel>`, plus `#<effort>` when the dispatch has an effort.
  - `gateway` gives the gateway id unchanged.
- `agents` lists the harness agent names.
- `modelProvider` is optional text or null. A provider has no slash.
- `modelBaseURL` is optional text or null.
- `defaultAgent` is optional text or null. A reported default must appear in `agents`.
- `sessionModel` is optional text or null. It is the model that the harness session runs on. An adapter without
  `modelPerDispatch` reports it, so the run records the model that the harness used.

- Names must be non-empty and contain no whitespace.
- An effort value must be a single word without whitespace, `#` or `/`.
- Unknown fields, bad types and invalid names refuse `bad-request`. The next action is to fix the report.

The base URL has these rules:

- The adapter strips credentials, query and fragment from `modelBaseURL` before it reports it.
- The core drops a base that carries credentials, a query or a fragment. It also drops a base that exceeds 2048
  bytes, or is malformed or unsafe. It then treats the base as unknown. This is not a refusal.
- The core does not store the base. It records only one fact: whether a `provider-prefix` base matches the gateway
  with a key available under the gateway settings when the report arrives.
- The core omits `modelBaseURL` from new logged requests. It does not rewrite older log lines.
- The core treats an older stored report with a base as unmatched until a new report arrives. It removes the base
  when it next saves the state.

A report can be absent:

- An absent report stays compatible with older adapters and run state. But dispatch then reports explicit
  `unmapped` actions that ask to update the adapter.
- A new report on `next` replaces the stored report and the gateway decision. So an updated adapter can repair an
  open run.
- An omitted report on `next` keeps both.

The adapter owns these naming facts. The core applies the mapping in one place:

- The core holds no provider name. It never puts a gateway id in `model` as a fallback.
- With `provider-prefix` and no provider, the core leaves `model` null. Its next action asks for adapter
  configuration or a session model with a provider.
- `gateway` dispatches can use the catalogue fallback of §7.4.
- `provider-prefix` dispatches may fall back only when the reported `modelBaseURL` matches the core's gateway base.
- This mapping does not check the harness's available-model list.

The core compares a base with the gateway base by these rules:

- The base must use HTTPS or loopback HTTP. It must have no credentials, query or fragment.
- Scheme and host are compared without case.
- Default ports are dropped. Trailing slashes are trimmed.
- Paths must match exactly.

The OpenCode shim reports these facts:

- It forwards the session's `model.providerID`. Only when that is absent, it uses the plugin option `modelProvider`.
- It forwards the selected provider's base URL, stripped to origin and path.
- It reports `general` as its default agent.

#### Usage reports

`usage` reports raw harness usage for a session that belongs to the run. This includes a child whose parent chain
reaches a run holder.

- The core accepts late reports for finished runs.
- The core refuses unrelated sessions.
- The core refuses messages created more than ten minutes after a recorded run finish.

The operation carries these fields:

| Field | Value |
|---|---|
| `session` | The session id. |
| `parentSession` | The parent session id, or null. |
| `source: opencode` | Fixed. |
| `semantics: opencode-v2` | Fixed. |
| `dispatch` | A dispatch object, or null. |
| `messages` | A list of assistant messages. |

- A dispatch has `call`, `agent`, `model`, `startedAt` in Unix milliseconds, and `briefSha256` of the exact prompt.
  It does not carry the prompt.
- The adapter captures `startedAt` in the subagent before-hook. Older reports may omit it.
- Each assistant message carries `id`, `model`, `agent`, `time`, `finish`, `error`, `tokens` and `cost`, as the
  harness exposes them.

The adapter sends reports by these rules:

- It sends new or changed messages after a successful turn.
- It sends an empty message list when a subagent returns a child id.
- It sends messages in batches of at most 200.
- It remembers each batch after any core reply, a refusal included. A transport failure stays retryable.

The core stores reports by these rules:

- It skips invalid messages and keeps valid ones. It returns their count in `skipped`, and their indexes and
  reasons in `skipReasons`.
- It appends records to `usage.jsonl`. On read, it keeps the last record per source, session, and message or
  dispatch call.
- It caps `usage.jsonl` at 16 MiB. A full file refuses `usage-file-full`. The core then marks the harness summary
  incomplete with that reason.

The core matches messages to dispatches:

- One dispatch claims all messages of its session.
- With several dispatches, each message matches the latest dispatch started at or before the message's creation.
- A message older than all dispatches matches the earliest dispatch.
- If `startedAt` is absent, the core uses the receipt time instead.

The core reads each message:

- A message is complete when its completion time, finish or error is present.
- Missing fields carry `not-exposed` or `message-incomplete`.
- A zero cost reported with tokens stays unknown with `zero-cost-reported`. The core keeps the raw value.
- OpenCode input excludes cache reads and writes. The relation of reasoning to output is unknown.
- The core assigns steps by message creation time.
- The core assigns roles by holder, brief digest or unique model match. Unmatched or ambiguous dispatches have an
  unknown role.
- Messages outside the run are excluded from totals.

#### Session undo

At `start`, the adapter may send `startMessage`, the starting user message id, and `startedAt`, the start time in Unix
milliseconds. It may send `startContext`, an ordered list of distinct message ids ending in `startMessage`, and
`startCompaction`, the latest completed compaction id or null. Both context fields come from the same successful
harness context read. A bad type, duplicate id or context without its final start message refuses `bad-request`
within the limits below. Each context list holds at most 512 ids, each at most 512 UTF-8 bytes. The core ignores an
oversized list and its start compaction watermark. It still starts the run with the starting message when one is available. The adapter may
keep only the last 512 ids through that message; their relative order still proves an earlier boundary.

The core saves the starting session and these fields with the run. Adoption and title ownership do not change them.
Older runs can lack this identity. A staged undo remains an undo even when the harness later clears it.

The adapter reports a staged undo with `session-reverted`, the starting `session`, `event: true`, a nonempty
`message` boundary and, when known, `eventAt`, the event creation time in Unix milliseconds. It may include
`messages`, an ordered list of current message ids, and `compaction`, the current compaction id or null. It may
target a `run` id. A snapshot uses `event: false` and may carry a boundary or null. An omitted `event` counts as
false. An oversized `messages` list is ignored, not treated as complete. Invalid fields refuse `bad-request` without
changing a run. A snapshot reply includes `tracking: false` when no open run records a starting message for that
session. If any run record is unreadable, the reply omits `tracking` rather than guessing.

The core stops only when all these facts hold:

- The run is open and its saved starting session matches the reporting session.
- The event time is strictly later than `startedAt`. Equal milliseconds do not prove their order.
- The boundary equals `startMessage`, or the saved `startContext` contains the boundary before its final
  `startMessage`.
- One run has this proof. When several runs match, an exact start-message match takes precedence. If several matches
  remain, the core leaves them open.

The timestamps must use the same reliable clock. The adapter must retain an undo that arrives during `start` and
retry it after start saves the run. Without either timestamp, the core cannot prove the order.

A `start` that refuses `judge-dispatch` (§5) saves no run. The agent repeats it with the judge's reply. So the adapter
sends the same `startedAt` for the repeat when its starting message is the same. It retains an undo that arrives
after the refused `start` and before the repeat, and reports it again with the `run` that the repeat saves.

Current context can omit messages without a completed compaction. So a missing start message is not proof, even when
the compaction id is unchanged. A snapshot never stops a run. A staged undo without proof returns `manualStop` with
the existing owner-confirmed stop action, except when the reported ordered context shows that the boundary is later
than every matching start message. An event strictly older than every matching start, an unrelated session and a
snapshot receive no such notice.

Before stopping, the core locks and reloads the run and checks the proof again. It clears open questions and keeps
progress, answers and `waitingFor`, as for a confirmed stop. It records `stopped.policy: undo` and appends the
request and reply to the log. Other open runs continue to guard their sessions.

The reply includes `releaseTitle: true` only when the stopped run still owns the reporting session's title and no
other open or newer run guards that session or owns its title. If another run cannot be read, the core does not
release the title. The adapter releases only when the stopped run still owns its most recent title write; a new run
can start between the core's check and the adapter's write.

The shared git folder's `adlc-next/undo-events/log.jsonl` binds each handled session, boundary and event time to its
selected run. It binds an ambiguous event to null. A lock serializes this choice across runs. The binding stays when a
run is archived. A repeated event cannot stop a different run. For the same undo-stopped run, a repeat can return
`stopped: false`, its `run`, `status: stopped` and `releaseTitle: true` when the same title safety check passes. This
lets another adapter instance release the title. An unreadable or invalid event log refuses the operation rather than
guessing.

#### Session titles

Replies to `start`, `next`, `done`, `answer`, `status` and `turn-ended` can carry `sessionTitle`. They carry it only
for the root session. `why` never carries a title.

- `start` sets the root session.
- `next` can resume the run from a different session. When that session's recorded parent chain reaches no run
  member, it becomes the root.
- A child inside the run never becomes the root.
- Old runs without a root get no title updates. Real runs with unreadable personal settings get none either.
- An undo-stopped run sends no further title updates. Other stopped runs keep their stopped title.

The adapter writes titles by these rules:

- It remembers the last title in memory and, when available, in plugin storage.
- On its first write, it replaces any existing title. After that, it skips unchanged titles.
- In the first 30 seconds, it repairs at most one difference, to account for the harness auto-title. This includes
  a one-time check at the end of that window.
- Any later difference means that someone renamed the session. The adapter then stops writing to it.
- Title updates run in the background. Their failures do not delay or change replies.
- On undo, the adapter restores the title from before its first write when its latest title still belongs to that run.
  It keeps a manual rename. If an older title record has no saved previous title, it uses `New session`.
- A failed undo title update is retried on a later tool call. A later run's title is not released by an earlier undo.
- The adapter does not rename child sessions.
- Worktree task names are not covered. The plugin API has no way to set them.

#### Turn ended and nudges

"A turn ended" is a capability, not an event name. The adapter maps it per harness version. For example, OpenCode
lists an idle event but never emits it.

- An unscheduled `turn-ended` may carry `turnId`, a non-empty completion identity scoped to the session. OpenCode
  forwards the top-level ID of its `session.execution.succeeded` event.
- The core saves handled identities with the run state. A repeated identity for the holder returns `duplicate: true`
  and `nudge: null`. It does not count the turn again, even after another turn or a core restart.
- If the core saves a nudge for an open run but cannot append its log entry, a repeat finishes the log and returns the saved nudge
  once, if the step and nudge state still match. It logs the recovery request and reply without counting the turn
  again. Otherwise the core logs and drops the stale nudge. An incomplete or invalid log refuses recovery and asks the
  owner to restore the log.
- An older adapter may omit `turnId`. Each such report is a distinct turn.
- When an identified child completion clears a dispatch, or arrives before its child is bound, the core keeps the
  identity in the dispatch history across later offers. A repeat does not clear a later dispatch or block its child binding.
- A reply with `wakeAfterMs` for an identified turn also carries `wakeId` and `wakeGeneration`. Each plugin may set
  the wake. It sends those values as `turnId` and `wakeGeneration` with `wake: true`.
- The core handles one wake for each generation. A repeat is silent and returns `duplicate: true`. When a wake
  rearms, the generation increases. A newer turn replaces the earlier wake.
- A tracked wake that refuses with `state-io` returns the same wake identity with a 5-second delay. The adapter
  retries that wake.
- A duplicate reply carries the current wake, when one is still active. The adapter cancels its old timer before the
  request and sets the returned wake. A scheduled wake without an identity keeps the older behavior.
- If a discovered run vanishes or cannot be loaded, `turn-ended` returns nothing.
- A nudge goes only to the session that owns the run. It goes at most three times per try at a step. Then the
  handover of §7.2 follows.
- A refused `done` that counts as a flail (§7.2) starts a new count.
- A refusal that does not count as a flail keeps the count. An example is a first planning `uncommitted-changes`
  refusal.

A reply can schedule a wake:

- A `turn-ended` reply may include `wakeAfterMs`. It is the remaining wait for the earliest eligible planning
  question, or for the holder's running planner or builder record to expire (§7.2).
- After that interval, the adapter calls `turn-ended` with `wake: true`. The adapter has no policy of its own.
- A scheduled wake does not fall through to ordinary step nudges, and does not use their budget. This holds after an
  owner answer too. One exception: a wake that finds the holder's own dispatch record expired nudges as an unscheduled
  turn end would (§7.2, a running planner or builder).
- When away mode is off, or the request is not relevant, the core keeps the normal silent or step-nudge behaviour.
  This holds with unreadable settings too.
- Unreadable settings with a relevant planning question are reported as an away failure.
- When the core takes an away answer, `nudge` lists the answers and asks the agent to call `next`. This nudge does
  not use the three-nudge budget.

#### Guarded sessions

On resume, the core adopts the new session. Every holder, its recorded ancestors and their subagents stay guarded
until the run finishes or stops (§7.1). Ancestors learned later count too.

A `start` from outside the run's session tree can be refused because that branch has an open run. If its nonblank request
differs from the run's request after trimming, the core records a block for that session. This is an exact text
comparison, not a judgment of the requests' meaning.

- The core saves the block under a separate policy lock. It does not wait for a long operation holding the run lock.
- If ancestry cannot be read, the core records the block for a session not already known to hold the run, then refuses.
- The refusal asks the owner whether to resume the existing run, not the agent to call `next`.
- Until the owner confirms the resume (§7.2), `next`, `done` and `answer` from a blocked session or its descendants
  refuse `resume-confirmation-required`. An unconfirmed session with intersecting ancestry also refuses unless an
  earlier run member already covered it. A separately confirmed session can continue.
- A blocked session stays blocked even if a call admitted before the refusal made it the holder.
- The block survives a core restart. It belongs only to that run. A same-text request, a holder or a session in the
  run's tree creates no new block. An existing block still applies.
- A blocked session keeps the guard coverage from run members known when its block was recorded. Another session's
  later adoption alone does not add guard coverage to the blocked session. Independent runs still apply.
- The core refuses unreadable, invalid, cyclic or overlong recorded ancestry when it makes the adoption decision.
- Eval runs block the same resume. They cannot use chat confirmation; continue in the holder session or stop the eval.
- A call admitted before the block was saved can still finish. Later calls see the saved policy.

- The guard checks every distinct open run that any session in the caller's whole parent chain belongs to.
- All those runs must allow the call. The first denial supplies the reason and the next action.
- With several runs, a denial names the run that denied it.
- A loop, or more than 32 parent links, denies the call.

A session outside the tree of a run that is open in its worktree cannot write. Its worktree is the one that the core
runs in. Examples of such a session are a Claude Code session after `/clear` or in a second terminal, and a new
OpenCode chat in the same folder.

A run is open in a worktree in these cases:

- Its branch is the branch checked out there.
- The worktree has a detached HEAD, and no other worktree has the run's branch checked out.
- The worktree has a detached HEAD, and git cannot list the worktrees.

The rule covers the session's subagents too:

- The guard judges the call as in a step where no path is writable and no step exception applies. It ignores
  harness-owned paths and listed commands. Reads pass. So do the `adlc_next` tool, questions and pages that pass the
  other guard checks.
- Every write is denied, shell commands with unknown writes included. The reason names the run and its open step.
  The next action is to resume the run in this session with `next`, to ask the owner to stop it with
  `adlc-next stop`, or to use another worktree.
- After `next` adopts the session, or after a confirmed resume and `next`, the session is in the run's tree. The open
  step's normal rules then apply.
- A run whose branch is checked out only in another worktree does not apply. With no open run in the worktree, the
  normal rules apply.
- A literal settings command keeps the rules of "The shell guard for settings" (§7.1). Personal settings are not
  files of the run.

The `claude-code.other-session-write-denied` and `claude-code.detached-head-fails-closed`
[vectors](../conformance/vectors/adapter/claude-code.jsonl) and the `serve.unrelated-session-write-denied`
[vector](../conformance/vectors/adapter/serve.jsonl) pin this rule.

#### When the core cannot start

When the core cannot start or fails, known reads (`read`, `glob`, `grep`, `list`) still pass. Other tools pass or block
by the check below. The adapter holds this logic because the core is down.

The adapter cannot validate saved run state without the core. So it fails closed: it blocks other tools whenever a run
entry exists, whatever that run's status or branch. It reads only these facts:

- The Git common directory. It starts at the real path of `ctx.location.directory`, the core's working directory. It
  does not start at each session's folder.
- The names of the entries in the `adlc-next/runs` folder there. A **run entry** is an entry whose name is a ticket id.

The adapter does not read `GIT_CEILING_DIRECTORIES`. It blocks other tools when:

- a run entry exists, as a folder or as any other kind of entry;
- `GIT_DIR` or `GIT_COMMON_DIR` is set, because the adapter does not guess which Git directory the core would use;
- the project path or the `.git` entry does not resolve, or the runs folder is unreadable.

Otherwise other tools pass. This trades availability for safety:

| Case during an outage | Other tools |
|---|---|
| No Git checkout, no runs folder, or only entries that are not ticket ids | Pass |
| An open run, on any branch, for any session | Blocked |
| Only finished or stopped runs | Blocked |
| A run that belongs to another worktree of the same repository | Blocked |
| A run entry or state that is unreadable or invalid | Blocked |

The owner restores the core, for example with `adlc-next doctor`, to use other tools again. The adapter shows one repair
notice per session per outage when it lets other tools pass.

- The `adlc_next` tool and the `/adlc-next` commands still need the core.
- The adapter retries the core on a later call, at least five seconds after the failure.

#### Native owner questions

A **native question prompt** is a harness tool that asks the person a question with options, notifies them, and waits
for the answer. The core asks owner questions through it in one of two ways:

| Way | Capability | Packet field | Who submits the answer | Harness |
|---|---|---|---|---|
| Hook-submitted | `nativeQuestion` | `nativeQuestion` (§7.2) | A harness hook gives the completed prompt to the core | Claude Code: `AskUserQuestion` and `PostToolUse` |
| Agent-submitted | `questions` | `questionPrompt` (§7.2) | The agent, with `answer` | OpenCode: the `question` tool |

An adapter reports at most one of the two capabilities. The rest of this section is about the hook-submitted way.

The hook gives the core the **completed prompt**, with these fields only:

| Field | Value |
|---|---|
| `tool` | The harness tool, as in the packet field. |
| `questions` | The entries that the agent asked. |
| `shown` | The entries that the tool reports it showed. |
| `answers` | The person's answers, keyed by question text, from the tool's result. Never from the agent's input. |

The core binds the answers only when all of these hold:

- The hook session holds the run, or is an ancestor of the holder.
- The run is open and outside eval mode, and its adapter reported `nativeQuestion`.
- `shown` equals `questions`.
- Each entry is the core's exact entry (§7.2) for a different open question of the answer prompt: the same `question`,
  `header`, `options` with labels and descriptions, and `multiSelect: false`.

For each entry, the core then does this:

- The answer is the value under the entry's question text in `answers`. An empty answer records nothing for that
  question.
- An option label picks that option. Any other text is the person's typed answer. It goes to the core word for word.
- The core records the answer through the checks of the `answer` op, by `owner`, under the run lock. Under the lock,
  it checks again that the session holds the run, and that the question is open and has the same entry.
- The log request has `op: answer`, `source: prompt`, `session`, `tool`, `question` and `text`.
- A refused answer, such as a handover answer that is not an option, records nothing for that question.

When nothing binds, or the core refuses an answer:

- The core records nothing for it. The run keeps waiting.
- The hook's text for the agent says why, and asks the agent to call `next` and show the prompt again.
- While a question of the answer prompt is open, the core keeps the reason in `ask-refusal.json` in the run's state
  folder. The packet shows it as `nativeQuestion.refused`. A recorded prompt answer removes the file.
- The run log gets a `prompt-mismatch` refusal.
- A session without an open run gets no text.

Only a harness hook reaches this binding. No op of the request interface does, so neither `serve` nor an MCP tool can
submit a completed prompt.

The binding of answers never signs a plan approval:

- `approve --chat` binds an answer to a prompt through a nonce that the agent never sees (§7.1, "Nonces"). A one-shot
  hook cannot keep such a secret.
- A harness's permission layer can answer a prompt in place of a person.
- So, by default, the owner approves with `adlc-next approve`, `approve --remote` (§7.1) or the approval page. The
  packet still carries a notice prompt (§7.2, "Packet field: `nativeQuestion`"), so the person gets a notification.
- A trusted base can opt in to plan approval through the prompt, with its own checks. See "Plan approval through the
  prompt" below.

##### Plan approval through the prompt

An owner with no terminal and no signing key, such as one who uses the Claude app on a phone, can approve a plan in the
native question prompt. This is off by default. It needs all of these:

- The run's trusted base sets `humanGates.promptApproval` to `allowed`, no file of the base sets it to `off`, and
  `humanGates.remoteApproval` is not `required` (§12). The core reads the base, never the working tree.
- The adapter reported `nativeQuestion`, the run is open and outside eval mode, and the open step is `plan-approval`
  with the approval question of the current covered plan open.

**The code.** For the open approval, the core keeps one **approval code** in `prompt-approval.json` in the run's state
folder. Only the core writes it.

| Field | Value |
|---|---|
| `code` | 12 random hex digits |
| `question` | The approval question id of the covered plan |
| `digest` | The covered plan's digest |
| `base` | The run's trusted base commit when the core drew the code |
| `issued` | When the core drew it, in Unix milliseconds |
| `used` | Whether a signature used it |
| `allowed` | The prompt that the guard let through: the tool call's id, the session, and the SHA-256 of the prompt's questions |
| `refused` | Why the last approval prompt signed nothing |

- The core draws a new code when the packet is built and no code holds. A code holds for its question, digest and
  base, while it is unused, for 30 minutes. A move onto a newer base (`rebase`, §7.2) voids it.
- The agent can read the code. It is not a secret. It binds one prompt to one plan, one use and a short time.

**The prompt.** The packet's `nativeQuestion` carries the approval prompt (§7.2). The client shows its question as a
headline, so the question is short. Its one entry has:

- the header `Approve plan` and the question `Approve this plan?`;
- the options `Approve plan`, `Change the plan` and `Stop the run`, in that order;
- for `Approve plan`, the description `Signs plan sha256:<first 8 hex>…<last 4 hex> (code <code>) as you, from this
  prompt.` The code file holds the full digest.

The prompt holds only while the core can render the current plan text and notices.

**Before the call.** When the guard allows the harness's question call, the hook gives the core the call's id and its
questions. The core records them in `allowed` only when the questions are exactly the current approval prompt, with
every description, the code holds, and the session holds the run. A call with an `answers` field never gets this far:
the guard denies it.

**The plan beside the prompt.** When the core records the prompt, the hook also returns the core's text of the plan:
the text of the chat approval question (§7.2, "Packet field: `approvalPrompt`"), then `Plan <the full plan digest> ·
code <code>.` Under Claude Code this is the hook's `systemMessage`, which Claude Code shows to the person and does not
give to the agent. The core renders it from the plan that the approval covers, so its sections are the planner's
words; the core drops control characters from them. The agent cannot change or hide the message. The hook's reply then holds only that message and no permission decision, so Claude Code's own
permission check still applies.

**After the call.** The core signs only when all of these hold. It checks them before signing and again under the run
lock:

- The trusted base still allows prompt approvals, and the session holds the run.
- The tool's result holds the questions that the agent asked. This only repeats the input. The answers that Claude
  Code's prompt fills are what shows that the prompt ran.
- The code is unused, is for the open approval question, the current plan digest and the current run base, and is
  less than 30 minutes old.
- The questions are exactly the core's approval prompt with that code.
- `allowed` holds the same call id, the same session and the same questions.
- The answer is exactly `Approve plan` or `Stop the run`.

**Stop.** For `Stop the run`, the core rechecks the same binding under the run lock, marks the code used, and stops the
run as a confirmed owner stop: `stopped.by` is `owner`, and the log request has `op: stop`, `source: prompt`, `code`
and `holder`. The run's work stays. Archive has no prompt route.

**Approve.** For `Approve plan`, the core marks the code used and signs the plan approval through the person path of §7.1: `Adlc-Actor: person`
and `Adlc-Approval-Source: prompt`. The run log entry `plan-approved` has `source: prompt` and `code`.

- `Change the plan` and any other answer act on nothing. The text for the agent asks it to use the change flow, or to
  reply to the owner's words.
- Any failed check signs nothing. The core keeps the reason in `refused`, and the next packet shows it as
  `nativeQuestion.refused`. A failed signature also used the code up, so the next packet carries a new code.
- The approval publishes to the run's own namespace, the branch mirror included (§9.1). When origin refuses the push,
  the approval stays signed and recorded, and the approval question is closed. The hook's text says that it is signed
  but not published, and asks the agent to call `done`. The next packets say the same and offer no new prompt. `done`
  publishes the approval again, as it publishes every pending ref. A terminal or relayed approval follows the same
  rule: its refusal says that the approval is signed and asks for `done`. A second `adlc-next approve` for the same
  plan signs nothing new: it publishes the signed approval again and returns its commit.
- A used code never signs again. The next packet carries a new code.

**Known limits.** The owner opts in knowingly. The record is provenance, not proof of a person, so it is weaker than
`approve --remote`:

- The guard denies agent commands that run the hook, and the step `plan-approval` lets the agent run only reads. But a
  process in the container that the guard does not see, such as one left running from an earlier step, can read the
  code and run both hooks with a forged input, the call id included. The core then signs.
- The opt-in gives that route a signature that the agent cannot otherwise get under Claude Code: the `adlc_next` tool
  has no `approve` action, and the guard denies `adlc-next approve`.
- The gate checks the source and the opt-in, not the binding. Only the run's signer and `signing.emailDomain` decide
  whether it certifies the signature (§10, "Prompt approvals").
- In a cloud session, the agent's container holds the owner's host token.
- A harness permission handler without a prompt can answer in place of the person (see "Owner questions under Claude
  Code").
- The gate accepts the source only where the trusted base allows it (§10, "Prompt approvals").
- `Approve plan` is the first option. If a Claude Code build or host turns on auto-resolve for this prompt, the prompt
  picks the first option after its countdown, and that approves the plan. The tool's result and the hook input are
  the same as for a person's pick, so the hook cannot tell them apart, and no setting shows that auto-resolve is on.
- The person reads the plan in the hook's message and in the agent's chat. Claude Code's terminal shows hook messages.
  Whether the Claude app shows them in a cloud session is not verified. If a client does not show them, only the
  chat shows the plan, and the agent writes the chat. The short digest in the approve option is then the only text
  from the core. The agent can also print text in chat that looks like the hook's message.
- Claude Code's hook input carries the permission mode. The core does not refuse an approval by mode, because a cloud
  session often runs in an automatic mode while a person still answers the prompt.

The planning [tests](../crates/adlc-core/tests/planning.rs)
`a_plan_approval_signs_from_the_prompt_only_for_the_recorded_prompt_and_a_fresh_code`,
`a_stale_code_or_a_code_for_another_plan_or_base_signs_nothing`,
`the_owner_stops_the_run_from_the_prompt_only_for_the_recorded_prompt` and
`without_the_opt_in_the_prompt_only_notifies_and_never_signs` cover these rules.

Known limits:

- The binding of answers adds no authority. The agent can still relay the owner's chat answer with `answer`, by
  `owner`. Plan approval through the prompt is different; see its known limits.
  `source: prompt` is a record, not a proof.
- The prompt notifies the person only as the harness does. Without either capability, the packet keeps the chat path,
  and the core's own notifications (§12, "Notifications") apply when the owner turns on `notify.waiting`.

##### A Cursor adapter

There is no Cursor adapter. This is what one would need for the hook-submitted way, from Cursor's public hook
documentation (`cursor.com/docs/hooks`):

- **Hooks.** Cursor reads hooks from `.cursor/hooks.json` or `~/.cursor/hooks.json`. Its agent events include
  `sessionStart`, `preToolUse`, `postToolUse`, `beforeShellExecution`, `beforeMCPExecution`, `beforeReadFile`,
  `afterFileEdit`, `stop` and `afterAgentResponse`. `preToolUse` can deny a call, so it can carry the tool guard.
- **Fail-open hooks.** By default, a hook that crashes, times out or prints bad JSON lets the action through. The
  adapter must fail closed itself, as `hook.mjs` does ("When the core cannot start").
- **The question tool.** Cursor's agent has a structured question tool, `AskQuestion`, with options and single or
  multiple choice. Reports from users say that some models and modes do not offer it.
- **What is missing.** The public documentation does not show that the `postToolUse` input of `AskQuestion` holds the
  person's answers, or that the agent cannot put answers in the tool's input. The adapter needs both facts, as the
  Claude Code table above shows them. Until they are shown, a Cursor adapter reports neither `nativeQuestion` nor
  `questions`.
- **Its own shape.** `AskQuestion` has another input shape than `AskUserQuestion`. The core then needs a rendering for
  that shape, named by `tool`.

Without the capability, a Cursor run asks in plain chat text. The person gets the core's own notification only when
they turned on `notify.waiting`.

#### The Claude Code adapter

Claude Code runs hooks as shell commands. Its adapter is a hook config and a small Node file,
[hook.mjs](../adapters/claude-code/hook.mjs). The file runs `adlc-next hook <event>` with the hook JSON on stdin and
prints the core's output unchanged. The core holds the mapping:

| Hook event | Claude Code event | Request to the core | Hook output |
|---|---|---|---|
| `session-start` | `SessionStart` | None | Context for the agent with the merged learnings, lines in `CLAUDE_ENV_FILE`, and the session-start record |
| `pre-tool-use` | `PreToolUse` | `tool-before` | Nothing for `allow`; a `deny` decision with the reason and the next action |
| `post-tool-use` | `PostToolUse`, matcher `AskUserQuestion` | None; the core binds the prompt's answers itself | Nothing, or context for the agent that says what the core recorded |
| `stop` | `Stop` | `turn-ended` | Nothing, or a `block` decision whose reason is the nudge |

- The session is `session_id`. A call with `agent_id` belongs to the child session `<session_id>:<agent_id>`, with
  `session_id` as its parent. A stop with `agent_id` sends nothing.
- `tool-before` carries `harness: "claude-code"`. The core accepts `opencode` and `claude-code` there and refuses any
  other value. The field picks the message tools ("Message tools") and the tool names in denials.
- The `post-tool-use` hook reads only `AskUserQuestion` calls. Every other tool passes in silence. See "Owner
  questions under Claude Code" below.
- `SubagentStop` has no hook. The `stop` hook refuses any input whose `hook_event_name` is not `Stop`. It exits 1 with
  a message that names both events, and it sends nothing to the core.
- `/clear` and a second terminal start a session id that has no recorded parent. While a run is open in the
  worktree, that session can read but not write ("Guarded sessions").
- `allow` prints nothing, so Claude Code still applies its own permission rules.
- On `pre-tool-use`, input that is not one JSON object, a missing session or tool name, a wrong event name and a core
  refusal all deny the call.
- Hook input over 1 MiB is not parsed. `pre-tool-use` denies the call with a reason, and other events exit 1 with a
  notice. The core reads the rest of the input and drops it.
- The core stops when the process that started it dies, so a killed `hook.mjs` leaves no running core.
- An unknown event exits 1 with a message. Claude Code passes over it. Exit 2 would block a call or a stop.
- The core reads `CLAUDE_PROJECT_DIR` as its working folder, and the current folder when it is unset.
- A one-shot hook cannot set a timer. So the adapter ignores `wakeAfterMs`, and the next stop reports the turn.
- Claude Code can run an `Agent` call in the background. While that dispatch is outstanding (§7.2, a dispatched
  subagent of any role), the first stop blocks once with the wait nudge, and later stops pass.
- When the hook input has `stop_hook_active: true`, the request carries `stopHookActive: true`. The core counts
  identical nudges for each session while that flag stays true. After 3 identical nudges (`STOP_HOOK_REPEAT_LIMIT` in
  [adapter.rs](../crates/adlc-core/src/engine/adapter.rs)), the next identical nudge becomes `nudge: null`, so the
  agent can end its turn. The core appends a `stop-hook-capped` entry to the run log. A different nudge, or a stop
  without the flag, starts a new count.

Before the check, the core maps Claude Code tools to the tool names of "How `tool-before` reads a call":

| Claude Code tool | Tool name |
|---|---|
| `Read`, `Write`, `Edit`, `MultiEdit`, `Bash`, `Glob`, `Grep` | The same name in lower case |
| `LS` | `list` |
| `NotebookEdit` | `edit` |
| `WebFetch`, `WebSearch`, `TodoWrite`, `Skill` | The same name in lower case |
| `Task`, `Agent` | `task` |
| `AskUserQuestion` | `question` |

- `file_path` and `notebook_path` become `filePath`. Other argument names stay.
- A tool not in the table keeps its name and arguments. The guard reads it as an unmapped tool (see "How
  `tool-before` reads a call").

Claude Code runs each call from the folder in the hook's `cwd`. A `cd` in a `Bash` call stays in effect for later
calls, so `cwd` can be a folder below the root or outside the repository. The core uses `cwd` as follows:

- For `Bash`, `cwd` becomes the `workdir` of the `bash` call. The guard's workdir rules then apply, the rules for a
  workdir outside the repository included.
- For a tool in the table, a relative `filePath` or `path` starts at `cwd`. An absolute path stays as it is.
- Without `cwd`, the call keeps its arguments, and relative paths start at the repository root.
- A `cwd` that is not a string with a root, such as a number, `null`, `""` or `tests`, denies the call.
- A `Bash` input with a `workdir` that differs from `cwd` denies the call.

The [claude-code-cwd vectors](../conformance/vectors/adapter/claude-code-cwd.jsonl) pin these rules.

The `session-start` hook appends these lines to the file that `CLAUDE_ENV_FILE` names. Claude Code applies them to
later shell commands of the session.

- `ADLC_NEXT_HARNESS=claude-code`, `ADLC_NEXT_SESSION=<session_id>`, and `ADLC_NEXT_HARNESS_MODEL=<model>` when the
  hook input has `model`.
- With `ADLC_NEXT_HARNESS=claude-code`, the command line uses `ADLC_NEXT_SESSION` when `--session` is absent.
- `start` then reports the Claude Code capabilities. `start` and `next` report the `harness` object.
- Any other value of `ADLC_NEXT_HARNESS` is a usage error.
- Without `CLAUDE_ENV_FILE`, the context tells the agent to pass `--session` with its session id.

The Claude Code capabilities are `toolHook`, `subagents`, `turnEnded` and `nativeQuestion`. All others are `false`:

- `modelPerDispatch`: Claude Code picks a model family per subagent, not an exact gateway model.
- `approvalPrompt`, `approvalPage`, `confirmPrompt`: a hook cannot replace a tool result, and a hook cannot keep a
  secret that the agent cannot read. The owner approves in a terminal or from another machine (§7.1).
- `questions`: this names the OpenCode `question` form, whose answers the agent submits. Claude Code reports
  `nativeQuestion` instead.

The `adlc_next` tool has no `approve` action, and the guard denies `adlc-next approve`. So for a run whose adapter
reported `nativeQuestion`, the `plan-approval` instruction, the `person-approval-required` refusal and the signing
denial do not ask the agent to relay an approval. They ask it to have the owner approve with `adlc-next approve`, the
`approveElsewhere` command, or the approval prompt when the base allows it. The `tool-before.approve-verb-*`
[vectors](../conformance/vectors/path-rules/tool-before.jsonl) pin the denial's text for each harness.
- `usage`, `judgeDispatch`, `notifications`, `commandExpansion`: not built for this adapter.

The `harness` object is `{"modelNaming":"gateway","agents":["general-purpose"],"defaultAgent":"general-purpose"}`,
with `sessionModel` from `ADLC_NEXT_HARNESS_MODEL` when it is set.

The agent calls the agent verbs through the `adlc_next` MCP tool (see "The `adlc_next` MCP tool" below). The
**agent verbs** are `start`, `next`, `done`, `answer`, `status`, `why` and `rebase`. As a fallback, the agent runs them in the
shell, and the context says so. The core sends such a `Bash` call to the guard as the `adlc_next` tool, with
`{"action": <verb>}`, only when:

- the command is one simple command whose first word is `adlc-next`;
- every word is plain text or single-quoted text, with no `$`, double quote, backslash, redirect, pipe, `;`, `&`,
  glob, `~`, `#` or line break outside single quotes;
- optional `--session` and `--run` values come before the verb, and a `--session` value names the calling session;
- a call with `agent_id` names its child session `<session_id>:<agent_id>` with `--session`;
- the verb is an agent verb.

Any other command goes to the guard as `bash`, so "Arguments to `adlc-next`" and the step rules apply.

A subagent shares the shell environment of its parent, and `ADLC_NEXT_SESSION` names the parent. So a `Bash` call with
`agent_id` is denied when it may run an agent verb as another session:

- an agent verb command without `--session`, or with a `--session` value other than its child session;
- any other command with a word that names the `adlc-next` program and a word that is an agent verb. Quotes, `+`
  joins and path folders do not hide a word. The check can refuse a command that only mentions both words.

The check skips a line in one case: each command segment that holds the program word only looks at it by name.
Searching text for the word counts as looking at it by name.

- A command segment ends at `;`, `&&`, `||` and a line break. A pipeline stays one segment.
- A segment only looks at the word by name when its first program is `cd`, `pushd`, `ls`, `wc`, `stat`, `pwd`,
  `test`, `[`, `grep`, `egrep` or `fgrep`, and each later program of the pipeline is `grep`, `egrep`, `fgrep`,
  `head`, `tail`, `wc` or `cut`. These programs only read their input. The segment has no redirect.
- The check reads the line with shell quoting. Text inside single quotes is data, so `grep 'a\|b'` is a search.
- A line with a background `&`, a here-document or a leading assignment, or with `$`, a backtick, a backslash,
  parentheses, braces or `#` outside single quotes, can hide a command anywhere. It is never skipped.

So `cd /src/adlc-next && git status` names no verb. Neither does `grep -rn 'fn done' /src/adlc-next | head`.
`x=adlc-next; $x done`, `echo done | xargs adlc-next`, `ls /usr/local/bin/adlc-next | xargs -I X X done` and
`cp /usr/local/bin/adlc-next /tmp/x && /tmp/x done` do.

The next action names the command with the child session. The command line then runs the verb as the child session. The `tool-before` call of the hook records its parent. Run-bound actions then require the holder
or an ancestor, as for any child session.

#### Owner questions under Claude Code

Claude Code implements "Native owner questions" with its `AskUserQuestion` tool and the `post-tool-use` hook.

| Part of the hook input | Who fills it |
|---|---|
| `tool_input.questions` | The agent. |
| `tool_input.answers` | Claude Code's permission prompt, with the person's answers. The guard denies a call whose input has `answers`. The prompt also replaces the field when the person submits. |
| `tool_response` | The tool. It returns `questions` and the `answers` of the permission prompt. |

- The hook gives the core `tool: "AskUserQuestion"`, `questions` from `tool_input`, and `shown` and `answers` from
  `tool_response`. It forwards nothing else.
- The hook session is `session_id`. A subagent's call names its child session, which never holds the run.
- Claude Code reads a missing `multiSelect` as `false`, and so does the core.
- A permission handler without a prompt, such as an SDK host's `canUseTool` or a permission prompt tool, can answer
  in place of a person, and can pass on the agent's input unchanged. Its answer counts as the person's. The owner
  configures that handler, and the guard denies agent writes to Claude Code's settings files.
- Claude Code's question prompt has an auto-resolve timer. When a permission result sets it, the prompt submits each
  question's first option after a countdown through the same path as a person's pick. The core records that as the
  person's answer. For a handover, the first option is `retry`; for plan approval, it is `Approve plan`. No setting
  shows it, so doctor cannot report it.
- The tool guard's reply to an `AskUserQuestion` call that the core recorded as the approval prompt holds only a
  `systemMessage`. `hook.mjs` passes that reply on; any other reply that is not empty or a deny still counts as a
  failed core.

The guard has these rules for this route, in every step:

- It denies an `AskUserQuestion` call whose input has an `answers` field, with any value.
- It denies an agent command that runs `adlc-next hook`, in the shell or in inline code, when it can read the program
  name. The denial says
  "`adlc-next hook` is the command that Claude Code's hooks run, not an agent command." Text that names `adlc-next`
  and `hook` is a marker, as for `mcp`. So a command with such text and code that the guard cannot read is denied.
  The exact form `adlc-next hook --help` stays a read.
- It denies a command whose program name it cannot read when a literal argument, in any place, is a reserved verb or a
  hook event. An unread name is built from a variable without a known value, a command substitution or a glob. The
  reserved verbs are `hook`, `mcp`, `update`, `grant`, `archive`, `reopen`, `__complete` and `answer` with
  `--remote`. The hook events are `session-start`, `pre-tool-use` and `post-tool-use`. The denial says "Cannot read the
  program name of this command, and an argument names a reserved adlc-next verb or hook event."
- It reads the text of shell code that the outer shell expands first for the two rules above. That is `eval`, a
  double-quoted `sh -c`, `env -S`, `script -c` or `ssh` command, and the text of each `$(…)` or backtick
  substitution, such as `echo $($X hook post-tool-use)`.
- It denies a command that calls another program as the adapter's hook is called. That is a code runner, such as
  `node` or `python3`, with a hook event as an argument, or a program whose first verb is `hook` followed by a hook
  event or `stop`. This covers a copy of `hook.mjs` and a renamed copy of the core. The denial says "This command
  passes a Claude Code hook event to a script or a renamed program".

The rule for an unread name reads any place, because a value can expand to more than one word, such as
`adlc-next --session`. So it also denies some ordinary commands in the steps that write. The common ones are
`$CARGO update`, `$NPM update`, `$GIT archive` and `$CLAUDE mcp`. The next action is to spell the program literally.
A variable with known literal values on the line is read as those values first, so `a=cargo; $a update` stays allowed.

These rules apply to shell commands only. Message and page text gets the signing scan of §8, without these rules, so
a message such as `* update the docs` stays allowed.

These rules read the command, not the files it runs. Known limits:

- In a step that lets the agent write and run files, a script, a test or a build file can run `adlc-next hook` with a
  forged input. So can a copy of `hook.mjs` that sets its event in its own text. The guard does not read the files
  that a command runs. The steps that wait for the owner, `plan-approval` included, allow only reads, so these forms
  are denied there.
- A command whose verb is also unread, such as `$CORE $VERB` or `H=hook; $CORE $H`, passes in a step that lets the
  agent write and run files. Known values are read for program names only.
- These forms also pass in such a step: a program that the guard does not know as a wrapper, such as `strace` or
  `npm exec`; a shell function that runs `"$@"`; PowerShell code; inline code in another language that builds the
  name; and a copy of `hook.mjs` run through its own `#!` line.
- `stop` and `dashboard` are not reserved words for an unread name, so `"$DOCKER" compose stop web` stays allowed. The
  core stops a run from the command line only in a terminal, and the agent's shell has none.
- For owner questions, the route adds no authority beyond the agent's relayed `answer`. For plan approval through the
  prompt, see that section's known limits.

The `claude-code.ask-user-question-*` [vectors](../conformance/vectors/adapter/claude-code.jsonl) and the
`tool-before.hook-*` and `tool-before.*-variable-program` [vectors](../conformance/vectors/path-rules/tool-before.jsonl)
pin these rules.

#### Merged learnings at session start

The `session-start` context ends with a short summary of the repository's **merged learnings**: the ledger lines of
"Propose learnings: `adlc-next learn propose`" (§7.1) whose target file still holds them. The summary delivers only.
It is never a gate, and it never changes the hook's exit code or the rest of its output.

The core reads the summary from the committed tree of the default branch commit (§9.3), never from the working tree
or the current branch. So a learning shows from the first session start after it merges.

| Rule | Value |
|---|---|
| Source | `.adlc/learnings/ledger.jsonl` and the target files of the default branch commit |
| A rule holds | Its target `REVIEW.md` has the line `` ## Learned rule `<id>` `` |
| A note holds | A line of the learned section of `AGENTS.md` starts with `` - `<id>`: `` |
| A skill holds | Its `SKILL.md` has the line `` # Learned skill `<id>` `` |
| Order | Ledger order. A repeated id shows once |
| Cap | At most 10 learnings and 1200 bytes. One last line counts the learnings that do not fit |
| Freshness | The first line names the first 12 hex digits of the default branch commit |

- Each line comes from a fixed template and the checked ledger fields `id`, `form`, `category`, `scope` and `target`.
  It never holds finding text, evidence references or text copied from a target file.
- The finished summary must pass the prose checks of "The sanitizer" (§7.1).
- No summary shows when any of these is true: no learning holds; there is no default branch or no ledger; a ledger
  line breaks the schema; the ledger is over 256 KiB; the summary fails a check; or a read fails.
- The OpenCode adapter has no session-start hook, so it shows no summary.
- The [session-learnings vectors](../conformance/vectors/adapter/session-learnings.jsonl) pin which learnings show.

#### The `adlc_next` MCP tool

`adlc-next enable` adds an MCP server named `adlc-next` to Claude Code. Claude Code starts it as `adlc-next mcp`, with
`ADLC_NEXT_HARNESS=claude-code` from the server entry. The server speaks JSON-RPC over stdio and offers one tool,
`adlc_next`. Claude Code names the tool `mcp__adlc-next__adlc_next`.

The server refuses to start when `ADLC_NEXT_HARNESS` is not `claude-code`. It prints the reason and exits 2. The next
action is to run `adlc-next enable` and restart Claude Code.

The tool takes these text fields, and no others:

| Field | Use |
|---|---|
| `session` | Required. The Claude Code session id of the caller. |
| `action` | Required. An agent verb. |
| `run`, `request`, `step`, `question`, `text` | As in the OpenCode tool. |

- The action is the core op of the same name, as in the OpenCode tool. The other fields go to the core unchanged.
- `start` reports the Claude Code capabilities. `start` and `next` report the `harness` object, without
  `sessionModel`. The server does not see `ADLC_NEXT_HARNESS_MODEL`, which only shell commands get.
- The tool has no owner action: no `approve`, `confirm`, `stop`, `grant`, `update` or `archive`. It has no `grant`
  field, so `start --grant` stays a shell command.
- The tool result holds the core's reply as JSON text.

An MCP call carries no session id, so the input names its session. The `pre-tool-use` hook judges every call to the
tool:

- It sends the call to the guard as the `adlc_next` tool, with `{"action": <verb>}`, only when the input has only the
  fields above, all as text, the action is an agent verb, and `session` names the calling session.
- A call with `agent_id` must name its child session `<session_id>:<agent_id>`. The denial names that session.
- It denies any other input before the core. Such an input never reaches the reading of unmapped tools.
- It denies any other tool of the `adlc-next` server. An MCP tool of another server stays an unmapped tool.
- The `session-start` context names the session id for the tool.

The server checks the arguments again. An input that the hook would deny gets a `bad-request` refusal as an error
result, and no core request.

Each call needs a session-start record (see "The launch environment under Claude Code"):

- The record of the session that the call names covers the call.
- A subagent's child session `<session_id>:<agent_id>` has no record of its own. The record of `<session_id>` covers
  it.
- Without a covering record, or with an unusable one, the server replies with a `launch-environment` refusal, and no
  verb runs.

The server runs in Claude Code's environment, and an agent can add an `env` entry to the server's config. So for each
call, the server applies the check of "The launch environment under Claude Code" with the covering record, before it
reads a grant or an eval config. A failed check replies with the `launch-environment` refusal, and no verb runs.

The guard denies an agent command that runs `adlc-next mcp`, in the shell or in inline code. From a tool call, its
requests could name any session. The denial says "`adlc-next mcp` is the MCP server that Claude Code starts, not an
agent command." The `claude-code.mcp-*` [vectors](../conformance/vectors/adapter/claude-code.jsonl) and the
`tool-before.mcp-server-verb*` [vectors](../conformance/vectors/path-rules/tool-before.jsonl) pin these rules.

When `hook.mjs` cannot run the core, it applies the rule of "When the core cannot start":

- It starts at the real path of `CLAUDE_PROJECT_DIR`, or of the current folder when that is unset.
- `Read`, `Glob`, `Grep` and `LS` pass. Other tools pass or are denied by the run-entry check.
- The core cannot start when the binary is missing, when it is killed, or when it exits with a code other than 0 or 1.
- For other events, the file prints the install message and exits 1.
- It shows no repair notice when other tools pass. A one-shot hook cannot count notices per session.

`adlc-next doctor` reads the Claude Code settings files at every level:

- `settings.json` in `CLAUDE_CONFIG_DIR` or `~/.claude`;
- `.claude/settings.json` and `.claude/settings.local.json` in the repository;
- the managed settings file of the machine: `/etc/claude-code/managed-settings.json` on Linux,
  `/Library/Application Support/ClaudeCode/managed-settings.json` on macOS and
  `C:\Program Files\ClaudeCode\managed-settings.json` on Windows.

Doctor always prints one `claude-code-hooks:` line, and the line does not fail doctor. When none of the files names
`adlc-next`, the line says `not installed`. A hook runs an event only when all of these are true:

- No file sets `disableAllHooks` to `true`.
- Its group has no matcher, an empty matcher or `*`. For `PostToolUse`, the matcher `AskUserQuestion` also counts.
- Its type is `command`.
- Its command is exactly `adlc-next hook <event>` or `node <path>/hook.mjs <event>`. Plain words, quotes, `~`,
  `$NAME` and `${NAME}` are allowed. Any other shell form, such as a list, a pipe, a comment or a substitution, is not.
- The `hook.mjs` path is absolute and the file exists. A binary path with a folder also exists.

The line is one of:

- `claude-code-hooks: not installed. …` when no file names `adlc-next`. The line says that a person runs
  `adlc-next enable` before the Claude Code session starts.
- `claude-code-hooks: ok (<files>)` when the files together run all four events.
- `claude-code-hooks: not active: disableAllHooks is true in <file>…` when a file turns the hooks off.
- `claude-code-hooks: not active: <Claude Code event>: <reason>; … in <files>. Fix: …` when a hook names
  `adlc-next` for an event but cannot run it.
- `claude-code-hooks: missing: <Claude Code events> in <files>. Fix: …` otherwise.

Doctor names the harness whose shell runs it, in one `harness:` line after the `claude-code-hooks:` line. The line
does not fail doctor.

| Line | When |
|---|---|
| `harness: claude-code (CLAUDECODE is set)` | `CLAUDECODE` is set and is not `0`. |
| `harness: openchamber (OPENCHAMBER_RUNTIME is set)` | Otherwise, `OPENCHAMBER_RUNTIME` is set. |
| `harness: opencode (OPENCODE is set)` | Otherwise, `OPENCODE` is set. |
| `harness: none detected (…)` | None of these is set. |

When the harness is Claude Code, the `gateway` fix and the `gh-auth` fix name "the shell or app that starts Claude
Code". Otherwise they name OpenCode.

When the harness is Claude Code, doctor then prints one `claude-code-session:` line. It checks the session-start
record of the current session. The line does not fail doctor, and doctor never writes a record.

- The current session is `ADLC_NEXT_SESSION`, or `CLAUDE_CODE_SESSION_ID` when that is unset.
- `claude-code-session: ok (session `<id>`)` when the record of that session exists and is valid.
- `claude-code-session: missing: this shell has no ADLC_NEXT_SESSION, …. Fix: …` when neither variable is set.
- `claude-code-session: missing: the adlc-next session-start hook did not record session `<id>`, …. Fix: …` when
  the record does not exist.
- `claude-code-session: missing: the session-start record of session `<id>` is unusable: …. Fix: …` when the file
  is not a valid record.
- `claude-code-session: skipped: no Git repository here, …` outside a repository.

The fix says that a person runs `adlc-next enable` before the session starts and then starts a new session. In a
cloud session, the environment's setup script installs the binary and runs `adlc-next enable --only claude-code`.

Doctor then prints one `claude-code-mcp:` line. It says whether Claude Code loads the `adlc-next` MCP server, and
so gives the agent the `adlc_next` tool. The line does not fail doctor.

- A Claude Code **cloud session** is one whose shell has `CLAUDECODE` set and `CLAUDE_CODE_REMOTE` set to `true`. It
  does not load MCP servers from the user's config file (§7.1), even when `claude mcp list` shows them. It loads the
  servers of `.mcp.json` at the repository root.
- `claude-code-mcp: ok (<file>)` when `.mcp.json` at the repository root has an `adlc-next` server, or otherwise
  when the user's config file has one and the session is not a cloud session.
- `claude-code-mcp: not loaded: this is a Claude Code cloud session, and it does not load MCP servers from
  <file>. …. Fix: …` when only the user's config file has the server, in a cloud session.
- `claude-code-mcp: missing: …. Fix: …` when no file has the server, in a Claude Code shell.
- No line outside a Claude Code shell when no file has the server.

In a cloud session, the fix says that a person runs `adlc-next enable --only claude-code --project` in the
repository, which adds the `adlc-next` entry of [mcp.json](../adapters/claude-code/mcp.json) under `mcpServers` in
`.mcp.json` at the repository root, commits `.mcp.json`, and starts a new session. Until then the agent runs the agent verbs in the shell. Elsewhere, the fix says that a
person runs `adlc-next enable` and starts a new session.

When the command line runs `start` or `next` in a Claude Code shell without `ADLC_NEXT_HARNESS`, the reply says why
the harness is unknown. This happens when the session-start hook did not run in the session.

- An `ok` reply gets `harnessUnknown`, an object with `reason` and `next`. The reason says that the session-start
  hook did not run. The next action says to act as each role or start a subagent, and to ask the person to run
  doctor.
- The `agent` entry of `dispatch.unmapped`, when there is one, takes the same `reason` and `next`.
- A refusal, and a reply outside Claude Code, have no `harnessUnknown`.

The `harness:` line, the `claude-code-session:` line and `harnessUnknown` only inform. The agent's shell can set
`CLAUDECODE`, `OPENCODE`, `OPENCHAMBER_RUNTIME` and `CLAUDE_CODE_SESSION_ID`. So no gate, guard, grant, eval check or
step decision reads these variables, and none of them changes what the core allows.

#### Chat approval

`approvalPrompt` means that the adapter gives every completed `question` call to `adlc-next approve --chat`. The call
carries the question's arguments and answers. The adapter replaces the tool result with the returned text.

- A harness reports `approvalPrompt` only when it has a question prompt that only the owner's client answers.
- A harness without it can still relay the owner's chat approval through the `adlc_next` action `approve`.
- In OpenCode 2.3.0, a plugin cannot create a form. Auto-accept modes can answer a permission request. So the
  adapter uses the built-in `question` tool.
- The client shows the session as waiting for that form.
- The adapter also forwards each synthetic message with metadata to `approve --chat`, with the answered message when
  the metadata names one. See "OpenChamber answers that arrive as messages" in §7.1.

#### How `tool-before` reads a call

- The core, not the adapter, knows which argument of which tool is a path.
- The core checks paths, not content. A content match gives false blocks. The one exception is a write to an existing
  test (see "Existing tests", below).
- The core parses shell commands and patches.
- OpenCode's `write`, `edit` and `multiedit` name their file under `filePath` or `path`. The core denies the call
  when a present key is not a string. It also denies the call when the two keys name different text.

An unmapped tool is a tool that [tools.rs](../crates/adlc-paths/src/tools.rs) does not map, such as an MCP tool. The
guard reads its path-like values as write targets and judges them by the normal rules. It fails closed:

- A path key is an argument name such as `path`, `paths`, `file`, `files`, `filePath`, `filename`, `notebook_path`,
  `to`, `dest`, `destination`, `target`, `output`, `directory`, `source` or `from`. The guard compares names in lower
  case and without `_` and `-`. So `file_path`, `filepath` and `FILE-PATH` are the same key.
- The guard reads path keys at any depth, in nested objects and arrays. Every nonempty string under a path key is a
  write target.
- Under any other key, a string is path-like when it is one line, is not a URL, and:
  - is an absolute path, a drive path such as `C:\`, or a home path that starts with `~`;
  - is `.` or `..`, or starts with `./` or `../`;
  - names a file or folder that exists in the repository, or a path whose parent folder below the root exists.
- `content`, `contents`, `old_string` and `new_string` hold file text, not paths. The guard does not read them.
- An unmapped tool writes nothing only when its arguments hold no path-like value.
- Arguments nested more than 8 levels deep, or with more than 1,024 strings, deny the call.
- Tools on the read list of the map stay reads. The eval-folder check applies to every tool.

#### Agent notes

The guard denies every write outside the repository. This includes the system temp folder and a harness's own
scratch folder. An agent keeps notes, such as a friction log, in one of these places:

- its reply in the chat;
- a path that the open step may write;
- a folder that the owner lists under `harnessOwned` in `.adlc/config.json`. Every step may write it.

The owner adds the folder to the committed `.gitignore` too, so notes stay out of the change. A `..` part or a link
that leads out of the folder gets the normal rules for its real place. The denial of a write outside the repository
names these places in its next action. The `tool-before.notes-*`
[vectors](../conformance/vectors/path-rules/tool-before.jsonl) pin this rule.

#### The signing check

For governed tool calls in every step, the core makes a best-effort check. It denies:

- `adlc-next approve`, including `--chat`;
- requests that answer a harness prompt, including requests that post a synthetic session message;
- git commands that write `refs/adlc/` or sign statement commits. These are `commit-tree`, `update-ref`,
  `symbolic-ref`, `fast-import` and `receive-pack`. They also include push, fetch, pull and send-pack refspecs that
  write `refs/adlc/`, glob destinations included;
- `hash-object -w` for commit or tag objects, or with `--literally`.

Plain blob writes stay allowed. The exact literal form `adlc-next <verb> --help` is a read and may name a reserved
verb. Extra or dynamic arguments do not get this exception. The check also reads the forms below.

- **Names:**
  - Program names in any case, with Windows extensions, and with trailing dots or spaces.
  - Dashed `git-<sub>` names.
  - The check compares ref names without case.
- **Prefixes and wrappers:**
  - Prefixes: shell control words, `coproc`, `builtin`, `noglob`, `nocorrect`, `time`, zsh's `-` and
    `function NAME`. So the check reads a function body where it is defined.
  - Every word after `time` that starts with `-` is a `time` option. `-o`, `--output`, `-f` and `--format` take a
    value.
  - Wrappers: `env`, `command`, `exec`, `sudo`, `doas`, `nice`, `timeout`, `nohup`, `setsid`, `chronic`,
    `unbuffer`, `flock`, `watch`, `xargs`, `parallel`, `script`, `stdbuf`, `arch`, `caffeinate`, `busybox`, `npx`,
    `bunx`, `pkexec`, `chroot`, `unshare`, `nsenter`, `chpst` and `setpriv`.
  - Chroot skips its new-root operand. Pkexec, chroot, unshare and nsenter with no program start a shell, so the
    check reads them as a shell that reads stdin.
  - Ssh runs its command words through a shell on a host that may be this machine. The check reads ssh options
    before and after the host, and reads the remaining words as one line of shell code.
    - It reads every `-o` value as shell code. This covers `RemoteCommand`, `LocalCommand` and `ProxyCommand`.
    - Ssh with no command, in a pipe or with a read redirect, is denied as hidden code.
  - Su's `-c`, `--command` and `--session-command` values are shell code anywhere on the line.
  - Runuser's `-c`, `--command` and `--session-command` values are shell code anywhere on the line, as for su.
    - With `-u` or `--user`, runuser runs its operands as a program.
    - Without them, the words after the user go to a shell. With no command, that shell reads stdin.
  - Sg runs the words after its group, and after an optional `-c`, as one line of shell code. With no command, it
    starts a shell that reads stdin.
  - Capsh runs the words after `--` through bash, and the words after `==` through capsh again.
  - Git rebase's `-x` and `--exec` values are shell code, also in an option group such as `-ix`.
  - Flock skips its lock-file operand. Its `-c` and `--command` forms supply shell code.
  - Watch runs its words as shell code, so the check reads them that way. With `-x`, it reads them as a program.
  - Npx and bunx read the package name without its scope or version. Npx's `-c` and `--call` forms supply shell
    code.
  - Find's `-exec`, `-execdir`, `-ok` and `-okdir` actions are programs. Each action ends at `;` or `+`.
  - Parallel runs its command through a shell. With no command, each input after `:::` is a shell command. A
    command that is `adlc-next`, `git` or a code runner gets its arguments from the inputs, so it is denied as
    hidden code. Parallel with no command and no inputs, in a pipe, is denied as hidden code too.
  - `cargo run` and `cargo r` run `adlc-next` unless `--bin` names another literal program, or `--example` is
    given. The check reads the arguments after `--` as `adlc-next` arguments.
  - The check reads each `alias` body as shell code.
  - The check reads env's attached and grouped `-S` and `-P`. It reads sudo's role, type, timeout and chroot options.
    It reads xargs' BSD `-J`/`-R`/`-S`, and both readings of script's `-t`.
  - Wrapper option groups use that wrapper's valued letters. A value takes the rest of the word. When its letter is
    last in the word, the value is the next word.
  - Inline runners have separate tables per program. `-l` takes a following value for lua/luajit, not for
    perl/ruby. Ruby's `-r` takes a value. Perl's `-M`/`-m` values stay attached.
  - Script's `-c` and `--command` forms supply code, even after its output-file operand.
  - The check puts env's split words before the remaining quoted operands. It checks them together as env options
    and a command.
  - Eval skips a leading `--`.
  - Quoted or escaped `builtin` and `time` still wrap commands. Quoted shell keywords such as `if` do not.
- **Code text:**
  - The check reads text run by `eval`, a shell's `-c`, here-strings and inline interpreters.
  - It parses shells and cmd. For other interpreters, it looks for reserved text markers. This includes changes of
    case and simple string joins.
  - It denies PowerShell encoded code.
  - The runners are POSIX shells, fish, csh/tcsh, PowerShell, cmd, Python/PyPy and the `py` launcher,
    node/nodejs/bun, deno eval, perl, ruby, irb, julia, lua/luajit, osascript, php, awk/gawk/mawk/nawk, the Tcl shells
    tclsh, wish and jimsh, and expect.
  - A runner name with a version suffix is that runner. Examples are `bash5`, `ruby3.2` and `zsh-5.9`.
  - A POSIX shell's `-c` is a flag. Its code is the first operand after all options, as in `bash -c -e CODE` and
    `bash -co pipefail CODE`. The check also reads the word right after `-c`, which csh and tcsh run.
  - Fish's `-c`, `-C`, `--command` and `--init-command` each take shell code as a value.
  - The check reads every operand after `deno eval` as code, so options may come between them.
  - Julia's `-e`, `-E`, `--eval` and `--print` supply code.
  - Expect's `-c` forms supply code. Expect without a script file reads code from stdin. In a pipe, with a read
    redirect or with `-`, it is denied as hidden code.
  - Shell options can begin with `+` as well as `-`.
  - Windows PowerShell (`powershell`, with its Windows suffixes) treats the first positional operand onward as command
    text by default. Explicit `-File` mode and pwsh's default positional operand stay script files.
- **Variables and pipes:**
  - The check reads variables or globs used as the program. It also reads dynamic approval arguments, git subcommands
    and ref targets.
  - A pipe into a shell or interpreter that reads code from stdin is always denied. Run `sh file` instead of piping
    code.
  - A script operand stays allowed, such as `git diff | python3 fmt.py`.
  - Pipe stdin follows shell `-c`, env split text and nested compound bodies.
  - The check counts every leading group opener, including after `then`, `do` or another `{`. Closers match their
    group. So a case-pattern `)` cannot discard an enclosing pipe scope.
  - This covers nested if/while, braces, subshells, arithmetic groups and case/esac.
  - A process substitution is denied as hidden code when it supplies a runner's script operand or read redirect. The
    same holds when it supplies a source/dot operand.
  - Commands inside process substitutions keep their pipe checks too.
  - PowerShell `-Command -` reads stdin.
  - Xargs into a code runner is denied.
  - Non-literal programs with reserved markers are denied as hidden code.
  - Otherwise, the check reads a simple variable program word that has known literal assignments on the line. It
    checks up to 64 possible values, in a pipe too.
  - Unreadable values or loop globs stay allowed. The exception is when they are piped, or when their arguments signal
    a protected command. A reserved `adlc-next` verb or a hook event in any argument is such a signal (see "Owner
    questions under Claude Code").
  - Both inherited `$CC $CFLAGS x.c` and `CC=gcc; $CC -o app main.c` stay allowed.
- **Git config:**
  - The check reads aliases and includes supplied by `-c`, `--config-env`, `GIT_CONFIG_*` or `git config`.
  - It reads config values with reserved text or glob refspec destinations.
  - Notes and unknown git subcommands that name `refs/adlc` are denied.
  - Read-only git commands and ordinary commit messages may name the refs.
  - A persistent `git config` write of a program key is denied. The program keys are `gpg.program`,
    `gpg.<format>.program`, `gpg.ssh.defaultKeyCommand`, `core.sshCommand`, `credential.helper` and
    `credential.<url>.helper`. Trusted git for evidence writes runs the signing program that a `gpg` key names. The
    core refuses the other keys in clone-local config before publication (§9.3).
  - The check compares the whole key without case. It covers every scope and file option, `--add`, `--replace-all`,
    the `set` form and long option prefixes, such as `--ed`.
  - A key that the check cannot read, such as `"$KEY"`, is denied in a write.
  - `--edit`, `-e` and `git config edit` are denied, because the editor writes text that the check cannot read.
  - `--rename-section` to a `gpg`, `core` or `credential` section is denied.
  - Reads (`--get`, `--get-all`, `--get-regexp`, `--list`, `get`, `list`) stay allowed. Unset and remove-section forms
    stay allowed, because they cannot add a value.
  - `-c`, `--config-env` and `GIT_CONFIG_*` set a program key for one git process only. The core never inherits them,
    so the check allows them for program keys. Steps that allow only reads still deny them ("`git -c` display keys").
  - `gpg.ssh.allowedSignersFile` stays allowed. Core verification sets its own allowed signers file and SSH program.
- **Harness replies:**
  - The check denies text that names a form or permission reply. That is `/form/` or `/permission/` followed later by
    `/reply`, `form.reply` or `permission.reply`.
  - It reads the arguments of `curl`, `wget`, `http`, `https`, `xh`, `xhs`, `opencode`, `nc`, `ncat`, `netcat`,
    `socat` and `telnet`.
  - It reads the code text of inline runners and Code Mode.
  - Listing forms stays allowed. File paths read by other programs stay allowed.
- **Other tools:**
  - The check reads command-like arguments of tools outside the known mappings. It compares key names without case,
    `_` or `-`.
  - The walk stops at depth 8 and at 1,024 string values. A call that exceeds either cap is denied.
  - The check reads each string array element alone and the array as quoted words. The exception is `args`, `argv`,
    `arguments`, `params` and `parameters`, which hold one argv.
  - The check reads a program and its argv in the same object together.
  - Command keys include `cmdline` and `run`. Program keys also include `bin`, `binary` and `exe`.
  - File-tool content is not command text.
  - The adapter does not list LSP tool names. So `lsp*` keeps its read classification. It still gets the
    command-argument checks in every step, planning included.

#### Eval mode

The guard refuses command text that names `ADLC_NEXT_EVAL` literally. This holds for any open run, and with no run.

- The refusal covers assignments, `env`, `export`, nested shells, inline code, PowerShell and `env -u`.
- The variable check also reads the shell parser's unquoted literal words. This closes simple quote splits.
- File contents are not command text.
- The denial says "Eval mode is set only by the process that starts the core."

The eval-folder check is lexical. The guard refuses tool paths and command text that name either dedicated eval
folder (§7.5) literally. This holds for reads as well as writes.

The check also compares the shell parser's quote-removed words. Quotes or escapes around a path segment, such as
`/outside/'eval'/key`, do not hide a folder. Shell code inside a word, such as `sh -c '…'`, is read the same way.

A recursive read names an eval folder when its root folder holds it. The root holds the folder when it is the folder
or an ancestor of it, `/` included.

| Reader | Recursive when | Root folders |
| --- | --- | --- |
| `rg`, `ag`, `ack`, `pt`, `ugrep`, `fd`, `find`, `bfs`, `tree`, `du`, `ncdu`, `dust`, `tar`, `zip`, `7z`, `rsync`, `mv` | always | each operand and the working folder |
| `grep`, `egrep`, `fgrep`, `zgrep` | `-r`, `-R`, `--recursive`, `--dereference-recursive` or `-d recurse` | each operand and the working folder |
| `ls`, `lsd`, `eza`, `exa` | `-R`, `--recursive`, or a tree option | each operand and the working folder |
| `cp`, `scp` | `-r`, `-R`, `-a`, `--recursive` or `--archive` | each operand and the working folder |
| `diff`, `rm`, `chmod`, `chown`, `chgrp`, `getfacl`, `setfacl` | their recursive option | each operand and the working folder |
| grep and list tools | always | `path`, or the working folder |
| glob tool | always | `path` joined with the pattern's folder before its first glob character |

- A reader counts at any word of a command, so wrappers such as `sudo` or `xargs` do not hide it.
- Every word that is not an option counts as an operand. A pattern word can make a false refusal; it fails closed.
- A glob operand counts from its folder before the first glob character. `/out*` counts as `/`.
- A root with a `$` expansion, a leading `~` or a backquote fails closed.
- A relative root read from a folder that the check cannot name fails closed.
- Plain reads that are not recursive keep the rules above. `cat /outside/notes` and `ls /outside` stay allowed.

The check joins each operand with every folder that the call may run from. It folds `.` and `..` before it compares.

- The folders are the tool's `workdir` or `cwd`, and each literal `cd`, `pushd` or `chdir` target.
- The folder options `-C`, `--chdir`, `--directory` and `--cwd` add their value as a folder, for any program.
- A later folder change is joined with every earlier folder. A failed `cd` can leave any of them current.
- Some folders cannot be named: a variable, a glob, `~`, `-`, `+N`, a bare `cd`, a split folder, `CDPATH` or more
  than 16 folders. Then the check fails closed. It refuses a relative operand that has a `..` part, or that starts
  with the last parts of an eval folder, such as `eval/key` for `/outside/eval`.

The check does not evaluate:

- shell globs or `~` in a read that is not recursive;
- a `cd` to a folder that the check cannot name, followed by a relative read with no `..` part and no eval folder name;
- inline-language indirection or script files.

Other guard rules may deny such commands on their own. The `tool-before.eval-*` and `tool-before.limit-eval-*`
[vectors](../conformance/vectors/path-rules/tool-before.jsonl) pin these limits.

#### Launch grants

The guard refuses command text that names `ADLC_NEXT_GRANT` (§12, "Run grants"), as it does for `ADLC_NEXT_EVAL`. The
same forms and limits apply. The denial says "A launch grant is set only by the process that starts the core." The
`tool-before.grant-*` [vectors](../conformance/vectors/path-rules/tool-before.jsonl) pin it.

The guard also refuses an agent command that runs `adlc-next grant`. The denial says "Granting a run is reserved for
the person." The terminal check of the verb (§7.1) holds even when the guard does not read a command. `start --grant`
stays allowed: the agent may start a run with a grant that the person already signed.

The guard also refuses an agent command that runs `adlc-next archive`. The denial says "Archiving a run from the
command line is reserved for the person." `approve --remote` and `stop --remote` fall under the rules for `approve` and
`stop`. The `tool-before.archive-verb` and `tool-before.remote-*` vectors pin these denials. The terminal check of each
remote command (§7.1) holds even when the guard does not read a command.

The guard also refuses an agent command that runs `adlc-next reopen`. The denial says "Reopening a run for a feedback
round is reserved for the person." The `tool-before.reopen-*` vectors pin it. The terminal check of the verb (§6)
holds even when the guard does not read a command.

The guard also refuses an agent command that runs `adlc-next answer` with a word `--remote`, or a word that starts
with `--remote=`, anywhere after the verb. The denial says "Answering an owner question from another machine is
reserved for the person." Command text that names `adlc-next`, `answer` and `--remote` is also a signing marker, as
`adlc-next` and `approve` are, so a renamed program or a wrapper does not get past the guard. The
`tool-before.remote-answer-*` vectors pin these denials. A relayed `answer` without that word
stays allowed. The terminal check of the command (§7.1) holds even when the guard does not read a command.

#### The launch environment under Claude Code

Under Claude Code, the agent's own shell starts the core. That shell gets Claude Code's environment and the lines of
`CLAUDE_ENV_FILE`. The agent can write that file, so its environment is not the launch environment.

The session-start hook runs in Claude Code's own process environment. It writes a **session-start record** for its
session to `<git common dir>/adlc-next/claude-code/`. The record holds:

- the SHA-256 of the `ADLC_NEXT_GRANT` value, or null when the variable is unset or empty;
- the SHA-256 of the `ADLC_NEXT_EVAL` value, or null;
- the path that `CLAUDE_ENV_FILE` names.

A later session-start of the same session replaces the record. With `ADLC_NEXT_HARNESS=claude-code`, the command line
checks the record before it reads a grant or an eval config:

- It reads the record of the call's session, from `--session` or `ADLC_NEXT_SESSION`.
- Each of `ADLC_NEXT_GRANT` and `ADLC_NEXT_EVAL` that is set must have the digest that the record holds.
- A missing, unreadable or invalid record holds no grant and no eval mode. No Git repository holds no record.
- A failed check prints a `launch-environment` refusal for the owner and exits 2. No verb runs.

To use a grant or eval mode under Claude Code, the person sets the variable before starting Claude Code.

With or without an open run, the guard also denies these calls:

- A write to the session-start record folder, by any tool. The denial says "Agents must not write the core's
  session-start records."
- A file write that names `ADLC_NEXT_GRANT`, `ADLC_NEXT_EVAL`, `ADLC_NEXT_SESSION` or `ADLC_NEXT_HARNESS` in its
  arguments, when its target is one of the files below.
- A shell command that names one of those variables in its arguments and may write one of the files below:
  - When the shell scan knows every write of the command, the command counts only when a write target is one of the
    files, names one of them, or holds `$`, `%`, `` ` `` or `~`.
  - Any other command counts when its text names one of the files. So `export`, `env`, unknown programs and writes
    through `$CLAUDE_ENV_FILE` or `~` count.
- A tool outside the known mappings, such as an MCP tool, that names one of those variables in its arguments, when:
  - a command-like argument, as "The signing check" reads them, is a shell command that counts by the rule above;
  - any argument that is not message text names one of the files below. The tool may name a folder and a file under
    separate keys, or its working folder under `cwd`. Message text is a string directly under `message`, `body`,
    `title`, `subject`, `description`, `comment`, `summary`, `note`, `reply`, `prompt`, `question` or `caption`;
  - a path-like argument, or an argument of one word such as `.envrc`, is one of the files below; or
  - the guard cannot read its arguments in full.

The variable check is lexical. It reads the text also without quotes, backslashes, `+` and spaces, so simple joins
count. Message text does not count unless it is a path. So a message to another session, or an issue comment, that
names the variables and a file below passes.

The files are:

- the file that `CLAUDE_ENV_FILE` names, in the core's environment or in the session-start record;
- shell startup files, such as `.bashrc`, `.profile`, `.zshrc`, `.zshenv`, `config.fish`, `.envrc`, PowerShell
  profiles whose name ends in `profile.ps1`, the files in `profile.d` and `conf.d`, and the startup files in `/etc`;
- Claude Code settings, `settings.json` and `settings.local.json` in a `.claude` folder. Their `env` key sets the launch
  environment.

The denial says "The launch environment is set only by the person who starts the harness." Other writes to the shell
files stay allowed. Writes to Claude Code's config files are denied by "Claude Code's config files" below. The `claude-code.launch-*` [vectors](../conformance/vectors/adapter/claude-code.jsonl) pin these
rules.

#### Claude Code's config files

With or without an open run, the guard denies a tool call that names a write to a file that sets Claude Code's hooks,
MCP servers or launch environment. An agent could otherwise rewire the hooks or the `adlc-next` MCP server. The files
are:

- each settings file that doctor reads: the user's `settings.json`, the project's `.claude/settings.json` and
  `.claude/settings.local.json`, and the managed settings file;
- `.claude/settings.local.json` in the home folder;
- `.claude.json` in `CLAUDE_CONFIG_DIR` and in the home folder;
- `.mcp.json` in the repository root and in `CLAUDE_PROJECT_DIR`.

- The guard reads a write as it reads a write to the personal settings file. File tools name their target. In a shell
  command, a redirect, a copy, a move, a link or a removal names it. A removal of a folder that holds one of the files
  counts too.
- Reads stay allowed. A `settings.json` outside a `.claude` folder stays writable.
- The denial says "Agents must not write Claude Code's settings or MCP server config." Its next action asks the person
  to change the file outside the agent.
- In a step whose write scope also denies the call, the step's reason comes first.

The `claude-code.config-write-*` [vectors](../conformance/vectors/adapter/claude-code.jsonl) pin this rule.

#### Stopping a run and the dashboard

Agent tool calls cannot run `adlc-next stop`. This holds through the shell and environment wrappers of "The signing
check" too. The exact `adlc-next stop --help` form prints usage and does not stop a run.

- The denial says "Stopping a run is reserved for the person." Its next action names the `confirm` action.
- Only the verb position is reserved. `answer handover-<step> stop` stays allowed.

The live dashboard can stop a run. So agent tool calls cannot launch it interactively.

- Literal `--once` and `--json` snapshots stay available in shell commands.
- Inline code in another language that names the dashboard is denied, even with those flags.

The run list only reads, so agent tool calls can run `adlc-next runs` with literal words. The rules in "Arguments to
`adlc-next`" still deny a variable or a substitution in its arguments.

#### Updating the core

Only the owner updates the installed core: on the core's confirmation page (`confirm` kind `update-core`, §7.2), in
their terminal, or with a signed remote decision from another machine (§7.2, "Remote decisions"). So the core denies agent tool calls that update it. This holds with or without an open run, for
shell calls and for command-like arguments of unmapped tools.

The core denies these forms:

- `adlc-next update` with any arguments, a release tag included. This holds through the shell and environment
  wrappers of "The signing check".
- Inline code in another language that names `adlc-next` and `update`.
- `cargo install` that names `adlc-core` or the core's repository.
- `npm`, `pnpm`, `yarn` or `bun` with an install word that names the core's npm package.
- A command whose program gives another program a terminal, such as `script`, `unbuffer`, `expect`, `tmux` or
  `screen`, when the command names `update`. `adlc-next update` reads a terminal as proof of a person.
- A named write to the running executable, such as `cp`, `mv` or a redirect. A named write to an `adlc-next` on
  PATH that is a link to the executable counts too.
- A shell command that names one of those paths, or its folder, with a writing program or as a redirect target.
  The writing programs are `cp`, `mv`, `install`, `ln`, `tee`, `dd`, `curl`, `wget`, `tar`, `bsdtar`, `unzip`,
  `rsync`, `scp`, `gh`, `ditto`, `rename`, `truncate`, `sponge`, `sed`, `perl`, `patch`, `rm`, `unlink`, `chmod` and
  `cargo`. `~/`, `$HOME/` and `${HOME}/` count as the home folder, quoted or not. After a `cd` or `pushd`, a
  writing program counts too when the command names the folder below the home folder, or a word whose last part is
  `adlc-next` or the executable's file name. The folder that `cd` or `pushd` names is not such a word. So a
  repository folder or a run folder whose path contains `adlc-next` does not count. Running the core by its path
  stays allowed.
- A named write to the executable's folder, when that folder is inside the working tree, or inside the main working
  tree of a linked worktree.
- An `adlc-next` command with a dynamic verb or a dynamic global option value before the verb, and a command that
  names `adlc-next` and `update` that the guard cannot read. A literal verb other than `update` with dynamic
  arguments is not an update. In a run, "Arguments to `adlc-next`" still denies it.

Rules for the denials:

- The denial says "Updating adlc-next is reserved for the owner." Its next action names the `confirm` kind
  `update-core`, the owner's `adlc-next update`, and the `updateElsewhere` field of `status` for a run without a
  page.
- Under Claude Code, the `adlc_next` tool has no `confirm` action, so the next action names no page. It says "The
  adlc_next tool has no confirm action, and the agent cannot update the core." It names the owner's
  `adlc-next update` in their own terminal for a local session, and the `adlc-next update --remote` command from
  `updateElsewhere` for a release build in a run. Otherwise, the owner starts a new session in an environment that
  builds from main. `adlc-next update` without a terminal gives the same next action when it runs under Claude Code.
- Claude Code's question prompt does not offer a core update. A process that the guard does not see could forge
  its hooks (§8, "Plan approval through the prompt"), and an install runs code on the machine.
- An unreadable form says "Cannot establish that this command does not update adlc-next."
- `adlc-next update --help` and `adlc-next help update` stay allowed. So does `update` as an argument of another verb,
  such as `answer handover-build update`.
- The guard reads command text. An agent that runs as the same user can still replace the file by other means.

#### Arguments to `adlc-next`

The guard denies a dynamic verb, a substitution, or an ambiguous global option value. Other shell and scope checks
still apply.

- For a verb not on the read-only list, the guard denies any non-literal argument. This includes an inherited
  variable, and a variable with a known value. The denial says "Cannot establish that this adlc-next command avoids
  a reserved action." For the literal verb `update`, it says "Updating adlc-next is reserved for the owner."
- Only the early-exit `help`, `--help`, `-h`, `--version` and `-V` options allow simple variable arguments. The
  variable must have no recorded value or an unknown value.
- Known values that name a reserved action or signing text stay denied.

These verbs are not on the read-only list:

- `status` and `why` can write run state.
- `dashboard`, `dash` and `version` pass through eval setup. Eval setup can create a temporary signing file.
- `report` bypasses eval setup, but it launches programs through PATH. So it is not proven read-only.
- The `--run` option of `report` may appear before or after the verb. A variable in either position is denied.

#### Hidden code, heredocs and nesting

- Unreadable eval or inline-code arguments are denied in two cases. The same line names a reserved command, or it
  sets a variable that the code uses.
- Variable program words follow the separate literal-value and hidden-code rules of "The signing check".
- Parse errors with reserved markers are denied.
- Substitution and backtick results stay opaque. Eval or an inline-code flag that takes one is denied as hidden code.
  The denial does not claim that the check found reserved text.
- The check reads inline flags only in the runner's own options, before its first operand. Flags in script arguments
  or inside a substitution do not count.
- A heredoc is denied when the code runner itself receives it as code. It is data, and is not denied, in two cases:
  - A different command supplies the data to a script.
  - The runner has a literal script operand, has no inline code and does not read code from stdin. An example is
    `python3 tools/gen.py <<EOF`. An interactive option such as `-i`, cmd, a `-` operand and a shell's `-s` keep the
    heredoc as code.
- Commands beyond the nesting cap of 8 are denied. The next action asks to flatten them.
- A bare inherited `eval "$SCRIPT"` stays allowed in a broad step.

This is not a shell sandbox. A harness without `toolHook`, or a parser bypass, can still use the owner's signing key.

#### Scoped commit forms

In `minimal`, `plan`, `questions`, `plan-approval`, `premortem`, `test-first`, `build`, `static-checks`, `mutation`,
`review` and `second-opinion`, the path guard also accepts these scoped commit forms:

- `git add -- <path>…`
- `git commit -m <message> -- <path>…`

`-q` or `--quiet` may come once before `--`, in either form, such as `git commit -q -m <message> -- <path>…`. It only
makes git print less.

A commit may add a second `-m` that holds only trailer lines, such as
`git commit -m <message> -m "Co-Authored-By: <name>" -- <path>…`. The second message qualifies only when:

- it holds 1 to 8 lines, and no line is blank;
- each line is `Key: value`, where the key is ASCII letters, digits and `-`, and starts with a letter or a digit;
- each value is not empty and holds no control character;
- it is literal text, with no expansion.

The forms qualify only when:

- each command runs alone or as a part of a command list ("Command lists"), from the repository root;
- the command has `--` and at least one literal relative path;
- every path is inside the step's `mayWrite`, or is the exact path that the test-command repair allows (§6);
- no frozen path is at or below any named path.

These do not qualify: other options, such as `-a`, `-f` or `--no-verify`, globs (even quoted), pathspec magic,
parent components, `git -C`, leading assignments, redirects, pipes and background jobs. The signing denial still runs
first.

- Name changed files, not a folder that holds a frozen file.
- A folder path qualifies only when `mayWrite` covers everything below it.
- Outside `minimal`, an ordinary `git commit -m x` stays unknown.
- `test-first` gains no other commands and no plan-file write permission. Its packet's `mayWrite` holds only test
  files. During repair, the guard also allows the exact `.adlc/config.json` path.

Review steps need these forms to commit reviewer answers, verifier verdicts and fixes without widening `mayWrite`.
Build steps need them because a narrow step, or one with frozen files, is not broad. Such a step denies other git
commands.

#### Plain commits in `minimal`

In `minimal`, the guard also accepts plain commits from the repository root. Other steps keep the scoped forms only.

- `git add [--] <path>…`
- `git commit` with `-m <message>`, `-a`/`--all`, `-am <message>` and `-q`/`--quiet`, with or without
  `-- <path>…`

Run them alone. Or join staging commands, followed by one commit, with `&&`.

- Named paths must stay inside `mayWrite`. They must not be or hold a frozen path.
- For a commit without paths, the guard reads the staged set with `git diff --cached --name-only --no-renames -z`.
- For `-a`, it also reads changed tracked files with `git diff --name-only --no-renames -z`.
- Both reads include submodule changes. The guard adds the paths that `git add` names in the same command.
- The guard refuses when a frozen path would be committed, or when it cannot read the set.

#### Hooks and filters in commit forms

The commit forms run repository hooks (`git commit`) and clean filters (`git add`). So the read-only rule for other
shell calls in these steps does not cover them.

In the build steps, these forms add no new reach:

- Those steps already run project code through the test command and the checks.
- `.git` stays frozen.
- The gate checks frozen files and plan approval itself.

`minimal` runs no project code otherwise. There, the guard accepts the scoped forms and the plain commits only when:

- the hooks folder that git would use (`git rev-parse --git-path hooks`) holds no hook; or
- the command starts with `git -c core.hooksPath=/dev/null`. When directory hooks are present, every command in a
  chain must use that prefix.

The guard reads hooks by these rules:

- Any entry not ending in `.sample` counts as a hook.
- The guard refuses config-defined hooks (`hook.<name>.command`), even with the prefix. `core.hooksPath` does not turn
  them off. Ask the owner to commit the change or to remove the `hook.*` entries from git config. Then call done.
- The owner can let one exact command run its hooks with `confirm` kind `commit-with-hooks` (§7.2). This covers
  the hooks folder and config-defined hooks.
- The guard refuses when git names a hooks folder that it cannot list. The exception is a folder that does not exist.
- No hook can run when the root does not exist. The same holds when git reports `not a git repository` or
  `invalid gitfile format`.
- The guard refuses on any other failure to resolve the hooks folder or to read config hooks.

These are known gaps:

- Clean filters and `core.fsmonitor` still run.
- Git config can name programs inside the work tree. It can do so directly, or through an `include.path` file that
  the step can write.
- `.gitattributes` chooses which filter applies.

In a linked worktree, `minimal` is broad and keeps the broad rule.

#### Read-only substitutions and loops

The shell reader cannot read some lines, such as a line with `$(…)`. The guard then tries to prove that the line only
reads. A proven line is a read in every step. The proof accepts only these forms:

- commands joined by `;`, newlines, `&&`, `||`, `|` and `|&`;
- a command whose program is a literal, unquoted name from the read-only list: `cat`, `grep`, `ls`, `head`, `tail`,
  `wc`, `echo`, `printf`, `pwd`, `true`, `test`, `[`, `diff` and `cut`;
- a read form of `date`, `sed`, `jq` or `python3 -I -m json.tool` ("Read forms"), with literal arguments;
- a command made only of assignments, such as `f=$(ls)`;
- `for NAME in WORDS; do LIST; done`, with a separator before `do`;
- `$NAME`, `${NAME}`, special parameters such as `$?`, and `$(LIST)` in words, also inside double quotes;
- read redirects, here-strings, descriptor copies such as `2>&1`, and writes to `/dev/null`, `/dev/stdout` or
  `/dev/stderr`.

The same rules apply to the commands inside each substitution and loop body. The proof also has these limits:

- An assigned name, and a loop name, must use only lower-case letters, digits and `_`. Names that zsh ties to
  program lookup, folders or its own tables are refused, such as `path`, `cdpath`, `fpath` and `commands`.
- Assignments before a program are refused, such as `x=$(ls) git status`.
- `printf` needs a literal first argument that is `--` or does not start with `-`. So `printf -v` is refused.
- These are refused: backticks, `$((…))`, `${…}` with an operator, `$'…'`, `$"…"`, subshells, process
  substitution, here-documents, background jobs, comments, `{name}>` redirects and other write redirects.
- Substitutions and loops may nest at most 8 deep.
- The working folder must resolve to the repository root.

A line that the proof refuses keeps the rule for unknown commands. The signing check runs before the proof. The
planning steps accept a proven line only when it has no assignment and no `for` loop ("Planning steps"). The
`tool-before.read-only-*` vectors in [tool-before.jsonl](../conformance/vectors/path-rules/tool-before.jsonl) pin
this rule.

#### Read forms

Some programs only read in some forms. The guard treats these forms like the read-only list, in every step:

| Program | Read form |
| --- | --- |
| `date` | Only a `+FORMAT` operand and these options: `-u`, `--utc`, `--universal`, `-R`, `--rfc-email`, `-I`, `-I` or `--iso-8601` with `=date`, `hours`, `minutes`, `seconds` or `ns`, `--rfc-3339=` with `date`, `seconds` or `ns`, and `-d`, `--date`, `-r` or `--reference` with a value. |
| `sed` | `sed -n LINESp FILE…`, where `LINES` is `N`, `$`, `N,M` or `N,$`. `--quiet` and `--silent` may replace `-n`. No file may start with `-`. |
| `jq` | A filter, then input files. The options may be `-r`, `-j`, `-c`, `-e`, `-s`, `-n`, `-R`, `-S`, `-M` and `-a`, alone or joined (such as `-rc`), their long forms, `--tab`, `--indent N`, and `--arg` or `--argjson` with a name and a value. No file may start with `-`. |
| `python3`, `python` | `python3 -I [-B] -m json.tool [OPTIONS] [FILE]`. The options may be `--sort-keys`, `--no-ensure-ascii`, `--json-lines`, `--tab`, `--no-indent`, `--compact` and `--indent N`, in full. |

- Every argument must be literal.
- `date -s`, `date --set` and a bare `date` operand set the clock. They are not read forms.
- Other `sed` scripts, such as `w`, `e` and `s///`, are not read forms. Outside the planning steps, `sed` keeps its
  own rule.
- `jq -i`, `jq --in-place` and every other `jq` option are not read forms. Some `jq` versions edit the file in place.
  A redirect keeps the normal path rules.
- `json.tool` with a second operand writes that file, so it is not a read form.
- `-I` runs Python in isolated mode, so it ignores the working folder and the `PYTHON*` variables. Without `-I`,
  Python imports modules from the working folder first. So `python3 -m json.tool` is a read only in `questions` and
  `plan-approval`, and only when all of these hold:
  - it is the whole command, with literal words, no assignment and no redirect, run at the repository root;
  - the root holds no file that ends in `.py`, `.pyc`, `.pyo`, `.pyw`, `.pyd` or `.so`, and no folder with any
    `__init__.*` file, such as an extension module `__init__.abi3.so`. A folder that cannot be listed counts as
    holding one.

  In other cases its denial names `python3 -I -m json.tool` and `jq`.
- A form that is not a read form keeps the rule for unknown commands.
- The `tool-before.read-form-*` vectors pin these forms.

#### Command lists

A command list is a shell line whose commands are joined by `&&`, `||`, `;` or line breaks. When the guard denies a
command list as a whole, it judges each part on its own. The line then passes when every part passes alone.

Each part must also be one of these:

- a read in the planning steps: a program from the read-only list, a read form or a proven read ("Planning steps",
  "Read-only substitutions and loops"), that writes nothing, not even through a redirect;
- a scoped commit form, `git add -- <path>…` or `git commit -m <message> -- <path>…` ("Scoped commit forms");
- as the last part, under Claude Code, an agent verb ("Agent verbs in a command list").

A first part `cd <folder>` passes when `<folder>` is the repository root, written as one literal absolute path, and
every separator of the line is `&&`. The later parts are then judged at the root. If the `cd` fails, no later part
runs. Any other `cd` part keeps the rule for the whole line, such as `cd .adlc && git add -- P`, `cd /repo; git add
-- P` or `cd /repo && ls; git add -- P`.

A read part cannot change what the decision on a later part reads, such as a file, a link, a folder, the working
folder or a variable. `printf -v` is not such a read. Without hooks, `git add` and `git commit` change only the index,
objects and refs, which no later decision reads.

Known gap: the guard judges every part before any part runs. A commit part can run git hooks, clean filters and
`core.fsmonitor` ("Plain commits in `minimal`"). A later part is judged without the effects of those programs. When the
same commands run as separate calls, each later call is judged after them. This has the reach of the known gaps of
"Plain commits in `minimal`".

A part of any other kind keeps the rule for the whole line. So do these lines:

- a line with `$`, a backtick, a backslash, parentheses, braces, a comment, a here-document or a background job
  (`&`);
- a line with more than 32 parts;
- a line with a signing command or an update of the core anywhere in it. Its denial stays.

So `git add -- P && git commit -m M -- P` passes when each command passes alone. `touch P && git add -- P` and
`echo x > P && git add -- P` keep the rule for the whole line.

The `tool-before.*-command-list-*` vectors pin these rules. The `tool-before.*-commit-cd-*` vectors pin the leading
`cd`.

#### Agent verbs in a command list

Under Claude Code, the adapter sends a shell call that is exactly one agent verb to the guard as the `adlc_next` tool
("The Claude Code adapter"). The guard reads two more forms as that tool:

- the agent verb command piped into `head` or `tail`, such as `adlc-next done | head`;
- that command as the last part of a command list, such as `date && adlc-next done | head`.

The forms qualify only when:

- the harness is `claude-code`;
- the command is `adlc-next [--run <id>] <verb> <word>…` with an agent verb and literal words, and no `--session`;
- `head` and `tail` take only a line or byte count, such as `-n 20`, `-5` or `--bytes=100`, and no file;
- the line has no redirect, no expansion, no backslash and no background job;
- in a list, the verb comes last, and only once. A verb changes the run's step, which the decision on a later part
  reads.

The other parts keep the rules of "Command lists". A subagent keeps the verb check of "The Claude Code adapter", so
it still names its own child session. The `tool-before.*-agent-verb-*` vectors pin these rules.

#### `git fetch`

`git fetch` changes no tracked file, but it writes refs and `FETCH_HEAD` under `.git`. So it is a write, not a read.

- A narrow step, or a step with frozen files, denies it. The denial says "`git fetch` writes refs and `FETCH_HEAD`
  under `.git`", and names the step's write limit.
- The next action asks the owner to run `git fetch` in their terminal.
- In `questions` and `plan-approval`, the denial of "Planning steps" comes first.
- A fetch into `refs/adlc/` gets the signing denial.
- The `tool-before.git-fetch-*` vectors pin this rule.

#### Planning steps

In `questions` and `plan-approval`, shell calls may run only programs from the core's read-only list. The scoped
commit forms are the exception.

- Programs from the read-only list and the read forms ("Read forms") may run. `printf` runs only when its first
  argument is literal and is `--` or does not start with `-`. So `printf -v NAME`, which assigns a variable such as
  `HOME`, is denied. So may a line that "Read-only
  substitutions and loops" proves, when it has no assignment and no `for` loop.
- Known read-only Git commands may run. For `git worktree`, only `list` is read-only. `git branch --show-current`
  and `git branch --list` are read-only too. Git can run configured helpers even for inspection, so this is not a
  sandbox.
- Git global options are limited to `-P`, `--no-pager`, `--no-optional-locks`, `-C .` or `-C ''`, and `-c` with a
  display key ("`git -c` display keys").
- Git arguments must be literal. Options that write output or explicitly run a pager or diff helper are denied. A
  later argument that looks like an option can be denied when the core cannot prove that it is data.
- No leading `NAME=value` assignments.
- The working directory must resolve to the repository root.
- Test runners, package runners and scripts are denied, even when their files are inside `mayWrite`.
- The normal path rules still apply to writes and redirects.
- Only the known read, write and shell tools, `adlc_next` and the message tools of the harness in use ("Message
  tools") are allowed. So are the harness read tools of the harness in use ("Harness read tools"). Other tools are
  denied.
- `python3 -m json.tool` without `-I` may run under the conditions of "Read forms".
- The read tools include `question`, which shows the chat approval prompt. They also include `task` (`subagent` in
  OpenCode 2).
- `approve` works only while `plan-approval` is open.
- The denial's next action names only tools of the harness in use. Under Claude Code it names `Read`, `Glob`,
  `Grep`, `AskUserQuestion`, the Claude Code message tools and the Claude Code harness read tools. Under OpenCode it names the OpenChamber forms of
  "Session discovery in planning steps".

`questions` and `plan-approval` wait for the owner, so the agent does not push in them.

- `git push`, in any form, is denied. The reason says that the step waits for the owner.
- The next action says that pushing waits until a later step. The core pushes the run branch itself when the owner
  needs it ("Packet field: `approveElsewhere`"), and the `pull-request` step publishes it.
- A harness hook, such as a Stop hook of a cloud session that asks for unpushed commits, does not change this rule.
  The next action asks the agent to reply that the push waits for a later step of the run, and to end its turn.
- The `tool-before.*-git-push-waits` vectors pin this rule.

Tools whose names end in `openchamber_render` are read tools in every step.

- Their arguments still pass the signing scan.
- One exception: while `plan-approval` is open, the guard allows arguments that equal the core's current
  `approvalPage` exactly (§7.2). The core scanned that page's text when it built the page. Any change to the
  arguments gets the full scan again.
- In an eval run, a page that asks for an answer is denied.
- Rendered arguments are not consent.

#### Message tools

A message tool sends text to a person or to another session and writes no file. The guard knows these tools from an
exact list for each harness, `MESSAGE_TOOLS` in [tools.rs](../crates/adlc-paths/src/tools.rs).

| Harness | Message tools |
|---|---|
| `claude-code` | `mcp__claude-code-remote__send_message` |
| `opencode` | None |

- A name matches only under its own harness, exactly, in the same letter case. Any other spelling, prefix or server
  is an unmapped tool.
- A message tool is a read in every step. The guard does not read its arguments as paths. In `questions` and
  `plan-approval` it passes the tool check of "Planning steps".
- Every string of its arguments passes the signing scan, as for a rendered page. So a message that names a signing
  command, such as `adlc-next approve`, is denied. The scan reads a message for signing actions ("Signing actions in
  messages").
- Its arguments still pass the launch-variable checks ("The launch environment under Claude Code").
- The tool can start a turn in the session that it reaches. That session is outside this run's session tree. While
  the run is open in this worktree, the guard denies that session's writes here when the session runs with the
  adapter's hooks ("Guarded sessions").
- Known limit: the tool can also reach the owner's other sessions, such as Remote Control sessions on the owner's
  computer. A reached session without the hooks, in a clone that shares this worktree's files, is not guarded. The
  owner controls which sessions run without the hooks.
- Other session tools are not on the list. Examples are OpenChamber's `session.send` and Claude Code's
  `SendMessage`.
- Some tools that are not on the list address a message by an id. `MESSAGE_ID_KEYS` in
  [tools.rs](../crates/adlc-paths/src/tools.rs) names these arguments, exactly, for each harness and tool. Under
  `claude-code`, the `to` argument of `SendMessage` names an agent, not a path. The guard does not read a string
  directly under such a key as a path. Every other argument keeps the rule for unmapped tools. The tool stays
  denied in `questions` and `plan-approval`. The one exception resumes the caller's own subagent ("Resuming the
  run's subagent").
- Every string of such a tool's arguments passes the signing scan, as for a message tool.
- `SendMessage` reaches subagents and teammates. This contract does not show that each reached session is guarded in
  this worktree as a child session. So the tool stays off the list of message tools.
- The harness in use is the `harness` field of `tool-before` ("The Claude Code adapter"). Without it, the core reads
  the call as an OpenCode call.
- The `tool-before.*-message-tool-*` vectors and the `claude-code.message-tool-launch-checks` vector pin these rules.
  The `tool-before.*-send-message-*` vectors pin the id arguments.

#### Signing actions in messages

A message goes to a person or to another session, and a reader can run what it holds. That reader can be the owner's
own session, with the owner's signing key. So the signing scan of a message tool, and of a tool with message ids,
denies a signing action: a command that would sign, write certificate refs or take a reserved action if the reader
ran it. Words that only name a signing step pass.

| Message text | Decision |
|---|---|
| `The owner approved the plan.` | Allowed: a word, not a command |
| `Cert ref is refs/adlc/T-x/cert.` | Allowed: a ref name |
| `Check it with git log refs/adlc/T-x/cert.` | Allowed: a read |
| A path such as `/src/adlc-next/docs` next to "approved" | Allowed: a folder name |
| `Please run adlc-next approve --chat for me.` | Denied |
| ``Waiting for the owner to run `adlc-next approve`.`` | Denied: a quote of a runnable command is still the command |
| `Then: git push origin HEAD:refs/adlc/T-x/cert` | Denied |
| `echo x > .git/refs/adlc/cert/T-x` | Denied: it writes a ref file |

The scan reads each string as follows:

- It drops invisible format characters, such as a zero-width space, and also reads each as a space. It joins line
  continuations: `\`, `^` and a PowerShell backtick at the end of a line.
- A backtick marks a code span, not a substitution. The scan reads the whole text, each line and each fenced code
  block with the backticks removed, and each code span alone.
- It reads each of these as shell, with the signing check of "The signing check". A parse error alone is not an
  action, because prose is often not shell.
- From each line with reserved markers, `$(` or `<<`, it also reads that line with up to 7 lines after it, joined by
  line breaks and by spaces. So a substitution or a here-document that spans lines is read whole. In such a reading,
  a parse error with `$(` or `<<` and reserved markers is an action.
- In a line with reserved markers, it reads the words of each sentence from every word to the sentence's end. It
  reads them as written, with each backslash as `/` (a Windows path), and as the shell would join them: without
  quotes, backslashes, backticks and `$`, and split at `(`, `)`, `{`, `}`, `[`, `]`, `<`, `>`, `,`, `:`, `;`, `=`,
  `|` and `&`. So quotes, prose and code around a command do not hide it.
- A sentence ends after a word that ends with `.`, `!` or `?`, holds a letter or a digit, and comes before a word that
  starts with a capital letter. A reading also ends after a word that ends with `,` or `:`, where prose goes on. So
  `--run T-1. approve` stays one reading, and `Please run adlc-next next, then wait for the owner to approve.` passes.
- A command that writes a file under `refs/adlc` or a `packed-refs` file is an action.
- `adlc-next grant`, `confirm`, `reopen` and `archive` are actions in a message, as they are in the shell.
- A request to a harness reply endpoint is an action, as in "The signing check". The scan also reads the text with
  percent escapes decoded.

The scan has limits that keep it fast. Past a limit, the message is denied, and the next action asks for a shorter
message.

- A line with reserved markers may hold at most 512 words.
- The scan starts at most 2048 readings across all strings of one call. A reading of several lines counts 2, plus 1
  for each 16 words.
- A reading of lines after a line with `$(` or `<<` may hold at most 512 words.

The denial says that the session that receives the message could run the command. Its next action asks the agent to
describe the step in words, such as "the owner approves in their terminal", without writing the command.

How the protection against a relayed approval holds:

- A message cannot carry a runnable signing command to a peer, in prose, in quotes or in code. So the agent cannot
  ask a peer session to sign.
- Under Claude Code, the `adlc_next` tool has no `approve` action, and the shell form stays denied. So a peer's words
  cannot become an approval through the agent. Only the owner approves, in a terminal, through `approveElsewhere`, or
  in the approval prompt that the `post-tool-use` hook binds.
- Under OpenCode, the agent can relay an owner's approval with `approve`, but OpenCode has no message tools.

Known limits:

- The scan cannot tell a request from a quote. A runnable signing command is denied in both.
- Some prose that holds the program word and a reserved verb in command order is denied, such as `Run: adlc-next
  update is reserved for the owner.`
- The scan reads words, not meaning. A message that describes a signing command in other words, without writing it,
  passes. The signing check of the reached session still applies when that session runs with the adapter's hooks.
- Rendered pages keep the marker scan of "Planning steps". A page goes to the person, not to a session.

The `tool-before.*-message-tool-*` vectors with issue 1165 pin these rules.

#### Resuming the run's subagent

Claude Code's `SendMessage` can resume a subagent that the session started earlier. The subagent keeps its context.
In `questions` and `plan-approval`, the guard allows `SendMessage` for one case: the caller resumes its own subagent
while the step's packet dispatches the planner.

The guard allows the call only when all of these hold:

- the harness is `claude-code`;
- the arguments are `to`, `message` and an optional `summary`, all text;
- `to` is an agent id: letters, digits, `-` and `_`, at most 128 characters;
- the core has recorded the session `<caller>:<to>` with the caller as its parent. So the subagent already made a
  tool call through the adapter's hooks, and its calls are guarded as a child session of the run;
- the open step's packet dispatches the planner now. The core records a planner offer only when the packet that it
  sends the caller has a planner dispatch ("Running planners and builders"), so the guard reads that offer. The run
  does not wait for the owner, and the offer has not expired;
- when a planner already runs for that offer, `<caller>:<to>` is that planner.

The message text still passes the scan of "Signing actions in messages". Any other `SendMessage` call keeps the rule
of "Message tools", and stays denied in these steps. In other steps, `SendMessage` keeps the rule for unmapped tools.

The `tool-before.*-send-message-own-agent-*` vectors pin these rules. Their context field `ownAgents` lists the agent
ids that the core would find. The `planning` test
`questions_let_the_agent_resume_its_own_planner_once_the_packet_dispatches_it` checks the core's part.

#### Harness read tools

A harness read tool reads only the harness's own state and writes no file. Examples are its list of deferred tools
and its queue of notifications. The guard knows these tools from an exact list for each harness,
`HARNESS_READ_TOOLS` in [tools.rs](../crates/adlc-paths/src/tools.rs).

| Harness | Harness read tools | Arguments |
|---|---|---|
| `claude-code` | `ToolSearch` | `query` (text) and, optionally, `max_results` (a whole number), and nothing else |
| `claude-code` | `ReadNotifications` | None |
| `opencode` | None | |

- A name matches only under its own harness, exactly, in the same letter case.
- The arguments must have the listed shape. A call with any other shape is an unmapped tool.
- A harness read tool is a read in every step. In `questions` and `plan-approval` it passes the tool check of
  "Planning steps".
- The signing scan of command-like arguments still applies.
- Other harness tools are not on the list. Examples are Claude Code's `ListAgents`, `TaskList` and `CronCreate`.
- The `tool-before.*-harness-read-*` vectors pin these rules.

#### Session discovery in planning steps

`questions` and `plan-approval` allow one more call: read-only session discovery. It has two forms.

Session discovery applies only to OpenCode calls. Under Claude Code, these forms are unmapped tools.

The direct form is the tool `openchamber`, in any letter case. Its arguments hold only `action` and, if present, a
`parameters` object.

The Code Mode form is `execute` with only a `code` string. After trimming, the code must hold these parts, in order:

1. an optional `return`;
2. an optional `await`;
3. `tools.openchamber(` or `tools["openchamber"](`;
4. one strict JSON object;
5. `)`;
6. an optional `;`.

- Nothing else may follow: no comment, no second statement, no second argument.
- No object in the JSON may repeat a key, at any depth.
- The JSON object must pass the same check as the direct form.

The read-only actions are `session.list`, `session.status`, `session.messages` and `projects.list`.

To discover the tool's signature, Code Mode also allows one literal `search({"namespace":"openchamber"})` call. It may
have an optional `return`, `await` and `;`. Its JSON object must have exactly that one field, without repeated keys.

- Neither call may be combined with another statement.
- Both calls still pass the signing scan of their text.
- Generic `execute` code stays denied. It can call `fetch` against the harness server and answer the approval prompt.
  It can also run work that no tool hook sees.

Any other action in either form is denied with its own reason. Examples are `session.create`, `session.send` and
`pr.watch`.

- The reason: starting, messaging or changing sessions is not allowed in these steps. A new top-level session has no
  parent, so this run's guard does not cover it.
- The next action tells the agent to report what it found, when the packet permits. The owner can take the session
  action in OpenChamber.

A refusal asks the agent to follow the current step packet. If the agent lacks the packet, the refusal asks it to get
the packet from the run's holder. The refusal does not tell the caller to call `next`. That could adopt the run into a
child or sibling session.

#### Not a security boundary

Neither the terminal check nor the chat prompt is a security boundary. Agent-relayed approval also trusts the agent's
account of the owner's words. A process that the agent started earlier can open a pty and drive `adlc-next approve`
when approval opens.

- That process may have started in a build step, in the background, or outside a run.
- It can also run `adlc-next approve --chat`, which has no terminal check.
- It can also answer the harness's prompt.

Only a signing key that requires the owner's touch or passphrase for each signature stops that attack. The host cannot
report whether a signature had that, so the gate cannot require it. `adlc-next doctor` names the key and recommends
such a key. [Signing keys](signing-keys.md) shows how to set one up. Tool-call checks cannot close the runtime limits
below.

#### Accepted signing limits

The signing check accepts these limits. The limit vectors live in
[tool-before.jsonl](../conformance/vectors/path-rules/tool-before.jsonl).

- **L1 — earlier processes:**
  - A process can wait for approval and drive a pty. It may have started in a build step, in the background (`nohup`,
    `setsid`) or outside the run.
  - It can also drive serve to get a nonce, and forge an approval or confirmation result.
  - A single-call vector cannot hold an earlier process.
- **L2 — open terminals:**
  - Existing ptys and tmux/screen sessions can receive one keystroke at a time, or be driven by session id.
  - Vector `tool-before.limit-sign-pty-keystroke` pins a single allowed keystroke in a build step.
  - Planning steps deny unknown terminal tools, but do not stop an existing process.
- **L3 — earlier files:**
  - The check does not read script files (`sh run.sh`, `source x`, `python3 x.py`), or git aliases that run scripts.
    It does not read hooks, `BASH_ENV`, `ENV`, or code in config files written earlier.
  - Vector `tool-before.limit-sign-script-file` pins this limit.
  - In broad steps, the check does not read git config that moves hooks, such as `core.hooksPath`.
  - A runner or source command may execute a literal script filename that a redirect or tee on the same line writes.
    Such a line is denied when it has reserved markers. This includes a runner's `<` input file.
  - Script operands use the runner's group-aware option table.
  - The check folds repeated slashes and `.` components before it compares names.
  - Passing a ref or marker to a script stays allowed. So does writing an unrelated file on the line.
  - The check does not resolve globs, equal absolute and relative names, changed working directories, or copies
    through cp/mv/dd. These same-line forms stay limits of the signing check. Other path checks still apply.
- **L4 — earlier state:**
  - Aliases, functions, exported variables and rc files may persist if the harness reuses a shell.
  - The [OpenCode adapter](../adapters/opencode/index.ts) forwards tool calls. It does not launch their shells. It
    does not prove whether OpenCode reuses them. The contract assumes no shell-persistence guarantee.
  - Git config written earlier, by code that the core could not read, can also persist.
  - The existing `tool-before.broad-unknown-bare-variable` vector pins inherited eval.
  - `git remote add --mirror=fetch self .` may configure a glob destination for a later fetch. Vector
    `tool-before.limit-sign-remote-mirror` pins this limit.
- **L5 — hidden interpreter names:**
  - Code can build names with `chr()`, base64 or reflection. It can also load code from files or the network.
  - Inline code can read more code from stdin, such as `python3 -c 'exec(input())'` after a pipe.
  - A program name built by substitution may show no reserved marker, such as `$(printf adlc-nex)t approve`.
  - Vectors `tool-before.limit-sign-inline-built-name`, `tool-before.limit-sign-inline-stdin` and
    `tool-before.limit-sign-substitution-name` pin these limits.
- **L6 — unlisted wrappers:** The wrapper and runner lists are closed. A program outside them can still run another
  program.
- **L7 — direct key use:**
  - `ssh-keygen -Y sign` or `gpg --detach-sign` can use the key and supply a signature for a commit object.
  - Ref-writer checks do not stop the key use itself.
- **L8 — short Windows names:** 8.3 program names such as `ADLC-N~1.EXE` stay outside name matching.
- **L9 — non-argv arrays:**
  - The check reads `args`, `argv`, `arguments`, `params` and `parameters` arrays as one argv. This keeps literal
    printed arguments.
  - A tool that instead executes each element as a whole command string is outside that mapping.
  - Vector `tool-before.limit-sign-argv-command-string` pins this limit.
- **L10 — argument names outside the map:**
  - Unknown tools can carry command text or arguments under other names, such as `payload`, `body`, `message`,
    `chars` or `flags`. The check does not read those values as commands.
  - Vector `tool-before.limit-sign-unmapped-key` pins command text under `payload`.
- **L12 — the run signer and grants:**
  - The agent's operating-system user can reach the run's signer. That key signs `policy` decisions (§9.3). So a
    process of that user can sign a `policy` statement or a `gate-record` that the run did not make.
  - A terminal grant is signed by the person's git signer (§12, "Run grants"). When the agent's user can reach that
    signer without a touch, a process of that user can sign a terminal grant too, as for a person's approval ("Not a
    security boundary" above).
  - The gate recomputes every policy decision against the trusted base (§10). That recomputation is the real
    boundary, not the signature. It allows no decision that the base's `humanGates` section and a valid grant do not
    allow.
  - A launch grant needs a grant key (§12, "Run grants"). A grant key that the agent's user cannot read, or a key
    that needs a touch for each signature, closes most of the gap for `grant` gates. A grant key on the same account
    as the agent does not.
  - The model approver is a second check, not a boundary (§7.2, "The model approver"). The agent's environment
    chooses its provider. It can only refuse a decision that the grant already allows.
  - A team that opens `trustRoot` lets a granted run decide after the plan on a change to its CI files, team rules or
    other trust roots. List a file that the gate itself runs from, such as the gate's workflow, in
    `humanGates.floorPaths` of either file. A change to it then keeps every decision after the plan with a person. The
    gate checks the changed paths against that list, not only the signals.
- **L11 — harness server reach:**
  - The agent's shell can hold the harness server's address and password. OpenCode puts `OPENCODE_SERVER_PASSWORD`
    in its environment.
  - The harness's own client can find the server without them.
  - A request built from parts that the check cannot read can answer the chat approval prompt. So can a script file
    or an earlier process.
  - Vectors `tool-before.sign-reply-*` pin the forms that the check reads.

#### `gh` read commands and `gh pr`

`gh pr view`, `list`, `status`, `diff` and `checks` have no known local writes in any step. `gh issue view`, `list`
and `status` have none either. A `gh api` read of one issue or pull request has none either.

- A `gh api` read names exactly one endpoint: `repos/OWNER/REPO/issues/N` or `repos/OWNER/REPO/pulls/N`. One of
  these parts may follow: `/comments`, `/events` or `/timeline`, and for a pull request also `/files` or
  `/commits`.
  - `OWNER` and `REPO` are plain names of letters, digits, `.`, `_` and `-`, or the `{owner}` and `{repo}`
    placeholders. `N` is digits. One leading `/` is accepted.
  - A query, a fragment, an escape such as `%2F`, a dot segment, a full URL and `graphql` stay unknown.
- A `gh api` read accepts only these options:

  | Option | Accepted value |
  | --- | --- |
  | `-X`, `--method` | `GET` |
  | `-H`, `--header` | an `Accept` header |
  | `-q`, `--jq` | any literal filter |
  | `--paginate` | none |

  - Any other option stays unknown. This includes the field and input options `-f`, `-F`, `--field`,
    `--raw-field` and `--input`, because `gh api` sends a `POST` when a field is given.
  - It also includes `--hostname`, `--cache`, `--template`, `--include`, `--preview` and `--verbose`.

- Only the `pull-request` step also recognizes `create`, `reopen`, and an `edit` that changes only the title or
  description.
- `edit` accepts only the long title and body options. Instructions always use inline text.
- `create` accepts only `--head`, `--base`, `--title`, `--body`, `--body-file` and `--draft`, and no operand. So
  `-R`, `--repo` and the reviewer options stay unknown.
- `reopen` accepts at most one operand, a pull request number, and no option. So `--comment` and a URL stay unknown.
- `pr`, `issue` or `api` must be the first argument.
- These stay unknown: leading options or environment assignments, and the editor and browser flags `-e`, `--editor`,
  `-w` and `--web`.
- `gh` also stays unknown after an earlier command on the same line sets a variable. That command is an assignment
  alone, such as `PAGER=x;`, or `export`, `declare`, `typeset`, `local`, `readonly` or `read`.
- All other `gh` commands stay unknown, such as `ready`, `comment`, `merge`, `checkout`, `close`, every other
  `gh api` form and every other `gh issue` command.
- Narrow or frozen steps deny unknown commands, apart from unlisted programs in build steps (below). The broad-step
  rule stays the same.
- Redirects still get the normal path checks.
- The separate shell restriction of the planning steps still applies, apart from the scoped commit forms.

#### Broad steps

A broad step has a `mayWrite` pattern that matches every path, and no frozen files. It may write only inside the
worktree. Writes outside the repository never pass.

Unknown shell commands stay allowed in a broad step. The core denies one when its text, quoted text included, holds:

- a link command: `ln`, `link`, `mklink`, `ditto`, `cp -s`/`-l`, or a visible symlink call;
- a `..` path segment;
- an absolute path outside the worktree;
- a path that starts with `~`, `$HOME` or `${HOME}`;
- a path that starts with a variable followed by `/`;
- a path whose literal or glob-matched segments follow an existing link outside the worktree.

The core also denies a workdir outside the worktree. These do not count as risks:

- `/dev/null`, `/dev/stdout` and `/dev/stderr`. They are the only exemptions from the absolute-path check. Temp
  folders are not exempt.
- `$1` and `$?`. They are not named variables.
- `HEAD..main`. It is not a path segment named `..`.
- Words made only of `/` characters, and `~` followed by a digit. They are not home or absolute path risks. Ordinary
  disk checks still apply to paths that start with `~` and a digit.

Narrow steps, frozen files and unknown non-shell tools keep their own rules. See "Unlisted programs in build steps"
for `test-first`, `build`, `static-checks` and `mutation`.

#### Broad steps: variables and escapes

- Other named variables, `$NAME` or `${NAME…}` with parameter operators included, start a path when `/` or `\`
  follows them directly.
- A bare variable argument stays allowed, such as `eval "$SCRIPT"`.
- In `${NAME…}` or `${N…}`, the value after a parameter operator gets the same path checks. The operators are `-`,
  `=`, `+` and `?`, with or without `:`, and `/`. So `${1:-/tmp/x}` is denied.
- An indirect `!` prefix and an array subscript do not hide that value.
- For `/`, `//`, `/#` and `/%`, the core checks the replacement after the pattern's closing `/`.

The core denies an ANSI-C `$'…'` word, and does not decode it, when an escape can produce a path character.

- These escapes can: octal `\NNN`, `\x`, `\u`, `\U`, `\c` and `\\`.
- Other escapes stay allowed, such as `\n` and `\t`. This matches the rule for runner words.
- The next action is "Write the path out without `$'…'` escapes."
- If tokenisation fails, a visible `$'` followed later by a `\` still counts as an ANSI-C risk. Unrelated parse
  errors keep their ordinary checks.
- Dollar-prefixed quote segments without escapes join like ordinary quotes. So `touch $'/'tmp/x` is denied.

Words get these checks too:

- Glued short-option values, and values after `=` or `:`, get the same path checks. The exception is `://`, which
  stays part of a URL.
- The core expands comma-separated brace alternatives within the shared scan budget. Each result gets the same path
  and disk checks.
- Braces do not hide command separators or quoted code. Lone `{` and `}` separate commands.
- The core also checks adjacent quoted word segments joined together.

#### Broad steps: working folders

- The scan follows literal `cd` and `pushd` targets. It keeps earlier folders as possible working directories.
- After a non-literal directory change, relative paths with a separator are denied.
- A `cd` with no folder, or with only options, goes to the home folder. It is denied, through `builtin` or with
  redirects too.
- Redirect targets, descriptor numbers and `{name}` descriptors do not supply a folder.
- `>&`, `&>` and `&>>` stay part of redirects. They are not command boundaries.
- `cd -` and an empty folder name are denied as unknown folders.

#### Broad steps: globs and the scan budget

- Glob scans conservatively match intermediate path segments on disk. The scan does not expand a final glob segment.
- Recursive `**` segments walk directories without following links. They check every link they find.
- Missing folders need no walk.
- Scans share a limit of 1,024 directory entries and expansion candidates per call. The core denies a call over that
  limit, or with more than 32 possible working directories.
- `?` is widened to `*`.
- From the first `[` to the end of a path segment, the whole suffix is widened to `*`. So a leading `]` or a POSIX
  class cannot hide a match.
- Unreadable paths are denied too.

#### Broad steps: command position and wrapped copies

`link` and `ditto` are commands only in command position. This includes after command wrappers, or at the start of a
quoted `-c` string.

- Shell control words, negation and command wrappers keep command position.
- `env -S` supplies the command. It is not a value to skip.

Wrapper option values keep command position too. These are the valued options:

- `xcrun`: `-sdk`/`--sdk` and `-toolchain`/`--toolchain`.
- `nice -n`/`--adjustment`.
- `timeout -s`/`--signal`, and `-k`/`--kill-after` with its duration.
- `env -u`/`--unset` and `-C`/`--chdir`.
- `exec -a`.
- `sudo`: `-u`/`--user`, `-g`/`--group`, `-C`/`--close-from`, `-D`/`--chdir`, `-h`/`--host`, `-p`/`--prompt`,
  `-U`/`--other-user`, `-r`/`--role` and `-t`/`--type`.
- `xargs`: `-n`/`--max-args`, `-L`/`--max-lines`, `-P`/`--max-procs`, `-I`/`--replace`, `-d`/`--delimiter`,
  `-E`/`--eof`, `-s`/`--max-chars` and `-a`/`--arg-file`.

`find`, `gfind` and `bfs` give command position to the word after each `-exec`, `-execdir`, `-ok` and `-okdir`. This
includes after an earlier action ends with `\;` or `+`. Plain arguments stay allowed, such as `make link` and
`make -ok link`.

The core denies a wrapped `cp` that has recursive or link-copy options.

- A `cp` is wrapped when it is reached through `env`, `nice`, `command`, `sudo`, `xcrun`, `timeout`, `nohup`, `exec`,
  `time`, `xargs` or a find action.
- The options are `-r`, `-R`, `-a`, `--recursive`, `--archive`, `-P`, `-d`, `-l`, `-s`, `--no-dereference`,
  `--preserve` with links, `--link` and `--symbolic-link`.
- A wrapped `mv` is denied too.
- `command -v cp` and `command -V mv` stay allowed.
- The next action is "Run cp or mv on its own line, without a wrapper, so the core can check the links it copies."
- Plain copies and moves on their own line get the ordinary path and carried-link checks.
- Copy link-option checks stop at the next command separator.

A line with an unknown command gets only the broad text scan. The exception is the `git -C` folder check below.

For the other broad-scan denials, the next action is "Run the commands separately, or without bash -c."

#### The `.git` folder

`.git` at the root and every path below it are frozen in every step. This does not make a broad step narrow. Git still
writes there through its own commands.

- Runner words and broad-scan words that name a path there are denied.
- An unquoted, unescaped glob in the root path segment that can match `.git` is denied. It need not exist on disk.
  Such globs normally need a leading dot.
- `?` and bracket suffixes are conservatively widened, as in disk scans.
- Broad scans deny a line that holds `dotglob`, or that assigns or exports `GLOBIGNORE`. These can make `*` include
  `.git`.
- Changes of case, and trailing-dot or trailing-space spellings, get the same check.

#### Folders that hold frozen paths

A folder that holds a frozen path is frozen too. So every guard check denies a write to the folder itself. For
example, `chmod -R 0 tests` is denied when `tests/a.rs` is frozen.

- Each literal folder above a frozen pattern counts, also when it is missing on disk. For `tests/unit/a.rs`, these are
  `tests/unit`, `tests` and the repository root.
- A frozen glob counts below each folder on disk where it could match. For `**/*_test.rs`, each existing folder
  counts.
- The repository root holds `.git`. So a write to the root itself is denied in every step.
- A path that is a file or a link on disk holds nothing. The checks of the link's target still apply.
- A copy, move or install into an existing folder writes the new entry in it, not the folder. The entry gets the
  ordinary checks.
- A transfer source that is a link counts as the link, not as the folder it points to.
- Removals, copies, moves and restores of a folder keep their own denials. These name the risk first.

Each denial starts with a capital letter or with a path in backticks. A denial names the root as "the repository
root".

The vectors include `tool-before.chmod-recursive-frozen-folder-denied` and
`tool-before.write-tool-frozen-folder-denied` in
[`tool-before.jsonl`](../conformance/vectors/path-rules/tool-before.jsonl). The tests are in
[`held_frozen.rs`](../crates/adlc-paths/tests/held_frozen.rs).

#### Existing tests

In a step whose `done` checks existing tests (§6, "Changes to existing tests"), the guard denies the same changes
early. The agent then does not spend a try on a change that `done` refuses.

- The core lists each file of the run's base that a pack's `testFiles` globs match. It leaves out the files that the
  approved `## Changed tests` names. Those stay writable.
- `write`, `edit` and `multiedit` may append to a listed file. The rule is the rule of `existing-test-change` (§5):
  the base lines stay an exact prefix, and the appended lines hold no focus or skip marker.
- The guard compares the file's new text with its text at the run's base, not with the worktree. Lines appended
  earlier in the run are new tests, so later edits and reformats of those lines pass the same rule.
  - `edit` and `multiedit` apply to the file in the worktree. The guard then checks the result against the base text.
  - Without the base text, the guard cannot prove an append, and it denies the write. This includes a base that the
    core cannot resolve: the core still lists the files.
- A restore puts back the file's committed text, so `done` sees no change that `HEAD` does not already hold. The
  other guard rules still apply.
  - A `write`, `edit` or `multiedit` whose result equals the base text, the `HEAD` text or the worktree text always
    passes this rule.
  - A shell command passes when it is one of these exact lines, run in the repository root:
    `git checkout <rev> -- <path>...`, or `git restore --source=<rev> [--staged] [--worktree] [--] <path>...` (or
    `-s <rev>`, `-S`, `-W`).
  - `<rev>` is `HEAD` or the full object id of the run's base. Each path is plain: no option, glob, quote, variable,
    space, `.` or `..` segment, and nothing under `.git`.
  - Git must write the committed bytes unchanged. The repository has no replace ref, no hook, and no `filter`,
    `ident` or `working-tree-encoding` attribute on the paths. Otherwise, or when git cannot tell, the line gets the
    normal check.
  - A redirect such as `git show <rev>:<path> > <path>` is not a restore. The shell writes through a link at the path
    before git runs. Any other spelling gets the normal check.
  - A restore to `HEAD` can bring back a change to a base test that is already committed. `done` still refuses that
    change.
- Every other write to a listed file is denied. This includes a patch, another shell write, a removal, a move and a
  write to a folder that holds the file.
- The denial has the message and next action of the `existing-test-change` refusal at `done`, for that one file.
  With an appended marker, it also names the marker.
- When the core cannot read the run, its plan or its approval, it lists no file. `done` still refuses.

The vectors are the `tool-before.existing-test-*` entries in
[`tool-before.jsonl`](../conformance/vectors/path-rules/tool-before.jsonl).

#### Known runners

A known runner writes through its own code, so the core finds no targets for it. The known runners are `cargo`,
`npm`/`pnpm`/`yarn` `test` or `run`, an install from the lockfile, `go test` and `pytest`.

- `cargo` with `install`, `binstall`, `uninstall`, `login`, `logout`, `publish`, `owner` or `yank` is not a runner.
- The cargo subcommand is the first word after `+toolchain` and the leading options. `-C`, `-Z`, `--config` and
  `--color` take the next word.
- An install from the lockfile is `npm ci`, `pnpm install --frozen-lockfile`, or `yarn install` with `--immutable`
  or `--frozen-lockfile`.
- Every argument must be literal. `-g`, `--global` and `--no-frozen-lockfile` make the command unknown.
- Other installs stay unknown, such as `npm install`. They can rewrite the lockfile.

An **answer-only step** may write only files in the `.adlc/` folder, or nothing. Examples are a reviewer, the
verifier and `second-opinion`. In such a step, a `cargo` command passes only in a read-only form:

- The subcommand is `bench`, `build`, `check`, `clippy`, `doc`, `fmt`, `help`, `locate-project`, `metadata`,
  `pkgid`, `read-manifest`, `run`, `test`, `tree`, `verify-project` or `version`, or the built-in alias `b`, `c`, `d`,
  `r` or `t`. A command with no subcommand, such as `cargo --version`, passes too.
- `fmt` has the word `--check` and no `--emit` word.
- No word starts with `--fix`, `--out-dir`, `--artifact-dir` or `--config`. An alias can shadow `fmt` or `clippy`.
- No word before `cargo` holds `CARGO_ALIAS_`, and every argument is literal.
- No word is `--bless`. No assignment is `TRYBUILD`, `UPDATE_EXPECT`, or `INSTA_UPDATE` with a value other than `no`.
- A target folder is `target` or a subfolder of it, written without `..`. This holds for `--target-dir`,
  `CARGO_TARGET_DIR` and `CARGO_BUILD_TARGET_DIR`.

Every other form is denied with the step's `mayWrite` in the reason, such as `cargo fmt`, `cargo fix`, `cargo add`
or `cargo update`. The next action is "Use a read-only form, such as `cargo fmt --check`, `cargo clippy` without
`--fix`, or `cargo test`. Write the answer file with write, edit or apply_patch." A command from the repository's test
configuration skips this check.

In every step, each word of the runner command gets the path checks of "Broad steps":

- `..` segments, absolute paths outside the worktree, and `~`, `$HOME` or variable paths;
- glued, `=` and `:` values, and braces;
- existing links on disk.

The checks cover leading `NAME=value` words and words after `--`. They do not cover the executable word itself.

- Only leading `NAME=value` values and Cargo `--config` values are split on whitespace and quotes. Glued short-option
  values in each piece get checked too. Other words stay whole.
- The core also checks the quote-stripped, backslash-removed, and `$'…'`/`$"…"` spellings.
- A backslash inside a Cargo `--config` value is denied, not decoded.
- ANSI-C words get the same path-character escape rule and next action as in broad scans.
- A named variable anywhere in a runner word or leading assignment value is denied, such as `$TMPDIR` or
  `${TMPDIR:-/x}`.
- Every `${…}` expression is denied, except plain `${digits}` and `${?}`. `$1` and `$?` stay allowed.
- A final glob segment in a runner word is matched on disk too.
- Only unquoted, unescaped wildcard characters expand in runner disk scans and in the `.git` glob check. Quoted or
  escaped patterns keep their literal path checks.
- All runners and their possible folders share one scan budget per call.
- Each folder that the runner may run from, after a literal `cd`, must be inside the worktree and outside `.git`.
- The core does not check link-command names or `CDPATH` words in runner words. So `cargo test symlink` stays allowed.
- Visible program arguments count too. So `cargo run -- ../x` is denied.
- In Go runner words, a segment spelled exactly `...` is a package wildcard. It is exempt only from the dots-only
  check. Every other path and disk check still applies to the word.

The next actions:

- For a path or folder denial: "Keep the runner's paths and folder inside the worktree, such as
  `--target-dir target/other`."
- For a variable denial: "Write the variable's value out in the command, such as `--target-dir target/other`."

Known gaps: config-file options, inherited environment values, and encoded separators such as the 0x1F of
`CARGO_ENCODED_RUSTFLAGS`.

#### Unlisted programs in build steps

A **listed program** has a rule in the guard: `cd`, `pushd`, `popd`, the link commands, the file writers, `git`,
`gh`, `adlc-next`, the known runners and the read-only programs. An **unlisted program** has no rule, such as `node`,
`make` or a repository script.

`test-first`, `build`, `static-checks` and `mutation` are narrow or have frozen files. The core checks their result
again at `done`, from git: a clean tree, the commit scope and the frozen files (§6, §7.2). So in these four steps a
shell line with unlisted programs passes when all of these hold:

- The core can read the whole line.
- Each unlisted program is a **plain call**: a literal name or a literal path, with its arguments.
- Every other command on the line passes its own rule. Redirects, file writers, links, runners and `cd` get the
  checks they get on any line.
- The line passes the scan of "Broad steps": no link command, no `..` segment, no path outside the worktree, no
  home or variable path, and no `.git` path.

These are not plain calls. They stay unknown:

- a wrapper: `env`, `command`, `builtin`, `exec`, `sudo`, `doas`, `nice`, `timeout`, `nohup`, `xargs`, `time`,
  `xcrun`, `script`, `stdbuf`, `arch`, `caffeinate`, `noglob`, `nocorrect` and `coproc`;
- `eval`, `source` and `.`;
- a builtin that changes later commands: `export`, `set`, `shopt`, `alias`, `unalias`, `declare`, `typeset`,
  `local`, `readonly`, `unset`, `trap`, `enable` and `hash`;
- a shell control word, such as `if`, `for` or `while`;
- an interpreter with inline code or code from standard input, such as `bash -c`, `python3 -c`, `node -e`, an
  `awk` program, or `sh` after a pipe. An interpreter with a script file is a plain call.

Other rules:

- A listed program in a form that its rule does not accept stays unknown, such as `git stash`, `gh pr merge` or
  `npm install`.
- A program called by a path outside the system folders is judged by its last path segment. So `./scripts/check.sh`
  is a plain call, and `./tools/git` stays unknown.
- The first program of the line may be a literal absolute or home path outside the worktree, such as
  `~/tools/slot.sh`. Running a program reads its file and does not write it. So the scan reads that word as the
  program's file name, and the rest of the line keeps every check. `/usr/bin/git stash` is read as `git stash`.
- While `ADLC_NEXT_CARGO_TEST_WRAPPER` is active, a line with any word that names Cargo is not a plain call, such as
  `slot.sh cargo test`. Cargo then runs only through the listed wrapper form ("Listed commands in review steps").
- Every other step keeps the rule that a narrow step, or one with frozen files, denies unknown commands.
- The test-command repair guard (§6) still denies.
- A scan denial uses the reason and the next actions of "Broad steps".

This rule accepts these limits:

- An unlisted program can change a frozen file or a file outside the step's scope. The guard does not see it. The
  core refuses the step at `done`, and the gate checks the frozen tests again (§10).
- An unlisted program can start any other program, also one that the guard denies by name.
- The list of wrappers and builtins is not complete.

The `tool-before.unlisted-*` vectors in
[tool-before.jsonl](../conformance/vectors/path-rules/tool-before.jsonl) pin this rule.

#### Listed commands in review steps

In `review` and `second-opinion`, a shell call may also run a listed command. The list holds:

- `test.command`;
- every `test.scopes` command;
- the static check commands of every built-in pack. They are selected by the same base and working-tree rule as the
  static check step (§11.1). A lint check is listed only if `staticChecks` overrides it.

When `ADLC_NEXT_CARGO_TEST_WRAPPER` is set, the list also holds the exact wrapper form of configured Cargo test
commands in `test-first`, `build`, `mutation`, `review` and `second-opinion`. While the wrapper is active, the shell
guard refuses direct Cargo commands in those steps. This blocks aliases that could run tests; core-run checks stay unchanged.

Before the config freezes, the current test commands must match those committed at `HEAD`. After the freeze, they must
match its record.

The call must:

- be one simple command whose words, after quote removal, equal the listed command's words, leading `NAME=value`
  words included;
- have no chaining, pipes, redirects, substitutions or `cd`;
- have a working directory that resolves to the repository root;
- use the exact absolute wrapper path from `ADLC_NEXT_CARGO_TEST_WRAPPER` when the wrapper form is listed.

In a static check, `{files}` matches one or more words. Each word must be a relative path to an existing file inside
the worktree. The word must not:

- start with `-`, `@` or `+`;
- have a `..` segment;
- be under `.git`;
- name a file that is frozen, writable by the step, or harness-owned.

A hard link to a frozen file is a known gap. `{files}` can still match the link.

- A listed command gets known-runner path checks over its literal words, including Cargo arguments after the wrapper.
- Review lists use only readable config that matches the run's frozen record. Without a matching frozen config, no review command is listed.
- Before the `test-first` freeze, wrapper commands are listed only when the current test commands match `HEAD`.
- A command that does not split is not listed.
- A listed command is only as safe as the config, scripts and other files it reads.
- The verifier runs it through the harness shell, not through the core's isolated run.

#### Restores that a review refusal asks for

In `review` and `second-opinion`, a pending answer refusal (§6, "Review: routes for reviewers") lets the agent run one
exact command line. The core builds it from these parts:

| Part | Meaning |
|---|---|
| `source` | The reviewed tree, as a full lowercase object id. |
| `paths` | The changed paths outside the reviewer answers, in the refusal's order. |
| `add` | The listed paths that only the working tree holds. `git restore` cannot name them until they are staged. |
| `commit` | The listed paths in `HEAD` or in `source`. `git commit` can name only these. |

The line joins these commands with ` && `, in this order. A command with an empty path list is left out.

1. `git add -- <add>`
2. `git restore --source=<source> --staged --worktree -- <paths>`
3. `git commit -m "Restore files outside the reviewer answers" -- <commit>`

The guard allows the call only when:

- the refusal is still pending: the review waits for reviewer answers, in the same round, on the same reviewed tree;
- the call is a shell call whose command equals the line exactly, from the repository root;
- every path is a plain relative path: letters, digits, `.`, `_`, `-` and `/`, with no `.` or `..` segment, no leading
  `-` and nothing under `.git`;
- the line names at most 64 paths, without duplicates;
- no listed path is frozen, and no frozen path is below a listed path.

Then:

- A frozen listed path denies the call, and the next action asks the owner.
- Any other call gets the normal decision.
- The restore does not widen `mayWrite`: file tools and other commands still may not write the listed paths.
- The "Existing tests" check still runs after the restore line is allowed.

#### `pushd` and `popd`

The core reads a literal `pushd` folder as it reads a `cd` folder. Later relative write targets join that folder.

- `popd` returns to a folder from an earlier command. The core cannot tell which, so the line's writes are unknown.
- `pushd +N` rotates the folder stack. The line's writes are unknown too.

#### Redirects on `cd` and `CDPATH`

The core checks a redirect on `cd` from the folder that the shell was in before the change. The shell opens the
redirect first.

`CDPATH` can move a relative `cd`. When a line assigns `CDPATH`, the core denies a `cd` to a relative folder in every
step. The exception is a folder that is `.` or `..`, or that starts with `./` or `../`.

- `printf -v CDPATH` and `printf -vCDPATH` assign `CDPATH`.
- A non-literal `printf -v` variable name also counts as setting `CDPATH`. This covers variables, dollar-prefixed
  quotes, globs and command substitutions, with either spelling of `-v`.
- An unreadable command with such a name is denied too.
- A plain literal name other than `CDPATH` does not count.
- A format or value that holds `CDPATH` does not set it.
- In broad steps, any `CDPATH` word in an unknown command is denied.

When the root is on disk, the core also denies a `cd` to a relative folder of that kind that does not exist there.
This holds in every step. The only exception is an earlier plain `mkdir`:

- The `mkdir` may have `-p`. Its operand must resolve to exactly the `cd` folder, from the `mkdir`'s working folder.
- Every command from that `mkdir` to the `cd` must be joined by `&&`. A `mkdir` after `||`, `&` or `|` does not
  qualify.
- A parent, a child, a redirect or another write target does not count.
- Unknown programs do not exempt a later `cd`.

Write the `cd` target as `./folder`, with the actual folder name. Or run the commands separately, so the core can
check the folder. A `CDPATH` from the harness's environment that matches a folder name in the worktree is a known gap.

#### Carried links

Copy and move commands that keep links can put an existing link at a new place. Examples are `cp -l` and
`cp --link`. The core checks each carried link like an `ln -s` link made at the new place.

- The core reads every carried link, including links inside a copied folder.
- Hard-link copies always get the carried-link checks, whatever `-L`, `-H` or `--dereference` say. This covers tools
  that keep the symlink. It conservatively checks tools that hard-link its target instead.
- A recursive hard-link copy also gets the folder-transfer checks on each source folder.
- A write through a new hard-link name changes the original file.
- Hard links made with `ln` (without `-s`), `link` or `mklink /H` get the same carried-link checks. This holds
  whatever `-L`, `-P`, `--logical` or `--physical` say. `ln` follows a source link by default on some hosts, not on
  others.
- The core reads a relative target again from the new place's folder.
- `mklink` reads `\` in quoted paths as a separator. So a relative symbolic target starts at the link's folder.
- With `cp --parents`, the new place keeps the source path under the destination folder, not only its basename. The
  core removes a leading `./`. Sources with `..` segments or absolute paths are denied for this form.
- These carried-link scans share one budget of 1,024 entries per call. It is separate from the unknown-command scan.
- Archives stay unknown commands.

The core reads a carried source through both the logical and the physical `cd` folder.

- The core folds only the `cd` folder as text. It reads the source operand on disk as written.
- Only relative operands need the logical `cd` folder. Absolute operands do not depend on the `cd` folder.
- An absolute `cd` folder may spell the repository root through a symlink. The core reads that spelling through its
  longest existing prefix.
- If the core still cannot place a root alias inside the root, it denies the call. The next action is "Spell the cd
  folder from the repository root."
- Other `cd` folders outside the root keep the physical read and the ordinary path checks.

The core denies a write through a carried link's new place in the same call. The next action is "Run the commands
separately: copy or move the link in one command, then write through it in the next, so the core can follow the
link."

#### `git -C`

Git commands may use a literal `-C <folder>` before the subcommand, repeated `-C` options included.

- A relative folder is resolved from the previous one. An absolute folder replaces it. An empty folder changes
  nothing.
- The core also recognizes `-P`, `--no-pager` and `--no-optional-locks` before the subcommand.
- Attached `-Cfolder`, `-c` with any other key, `--config-env` and other global options stay unknown, apart from the
  scoped commit forms.
- The shell opens redirects in its own folder, not in Git's `-C` folder.
- Known read-only Git commands can read from another directory, outside the worktree too. Their redirects still get
  the normal write checks.
- Git can run programs from its configuration. So this read classification is not a sandbox.
- On Windows roots, a `-C` folder that begins with `/` or `\` without a drive is denied. Use a drive-qualified or
  relative path.

#### `git -c` display keys

Git commands may use `-c <key>=<value>` or `-c <key>` before the subcommand when the key is a display key. A display
key only changes how git shows its output. Git runs no program for it.

- The display keys are every `color.*` key, `core.quotePath`, `log.abbrevCommit`, `log.date`, `log.decorate` and
  `log.showRoot`.
- The core compares the key without case. The `-c` value must be a separate literal word.
- This is an allow-list. Many keys make git run a program, such as `core.pager`, `core.fsmonitor`, `gpg.program`,
  `diff.<driver>.textconv` and `alias.*`. An allow-list stays closed when git adds such a key.
- Any other key stays unknown. So steps that allow only reads deny it, such as `plan`, `questions` and
  `plan-approval`.
- `--config-env` stays unknown, because the core cannot read the value. `GIT_CONFIG_*` assignments are denied, like all
  Git environment assignments before a command.
- The read-only substitution proof runs no git, so a substitution cannot reach these forms.

The `tool-before.*-git-c-*` vectors in [tool-before.jsonl](../conformance/vectors/path-rules/tool-before.jsonl) pin
this rule.

For `git rm`, `mv`, `restore` and `checkout`, every `-C` folder must resolve inside the worktree. It must be outside
the worktree's `.git` folder and outside any nested or bare repository. When the root exists on disk, each folder must
also exist and be readable.

The core denies these `-C` write commands when:

- an earlier command in the line has known writes, runs a known runner, or is unknown. The earlier command could
  change the selected repository after the check;
- a later command is unknown, in broad steps too;
- a pipeline or a background `&&`/`||` list may run another writer or unknown command at the same time, in either
  order. Read-only companions stay allowed;
- shell analysis cannot parse or classify the whole line, and a literal or opaque view shows a recognized `git -C`
  writer. This holds in broad steps too. Run the Git command separately.

The personal-settings scan runs even without an open run. It treats these as possible writes to the settings file:

- a whole-worktree Git operation in another or an uncertain repository;
- a named `git -C` write whose folder is outside the worktree, missing, unreadable, or inside a nested or bare
  repository. This holds even when its named target is a different file;
- a prior or concurrent writer or unknown command together with a `git -C` writer;
- an unreadable line that holds a `git -C` writer;
- an ambiguous Windows folder.

These checks may deny a command that would not touch the settings file.

The scan accepts a `git -C` writer in a separate repository outside the worktree, such as a scratch clone. It accepts
the writer only when it can prove from the disk, without running git, that git writes below the `-C` folder alone:

- The line holds only plain `git` commands, with no environment assignments. The usual rules for earlier and
  concurrent `-C` writers still apply.
- Each `-C` folder exists. It is not inside the worktree, and the worktree is not inside it.
- The folder holds a real `.git` folder with a valid `HEAD`, `objects` and `refs`. So git does not search the parent
  folders. A `.git` file, a symbolic link and a linked worktree are not accepted.
- The repository config sets only these keys: `core.repositoryFormatVersion`, `core.fileMode`, `core.bare`,
  `core.logAllRefUpdates`, `core.ignoreCase`, `core.precomposeUnicode`, `core.symlinks`, `core.autocrlf`,
  `core.eol`, `core.safecrlf`, `remote.<name>.url`, `pushurl`, `fetch` and `tagOpt`, `branch.<name>.remote`, `merge`
  and `rebase`, `user.name`, `user.email`, `commit.gpgSign`, `tag.gpgSign`, `extensions.objectFormat` and
  `init.defaultBranch`. Any other key, an include and a continued value stay unproven.
- The hooks folder holds only `*.sample` files.

The scan then checks the folder as the writer's worktree. A repository whose worktree holds the settings file is a
named write. Global and system config cannot move a repository's worktree. They belong to the person.

#### `git restore` and `git checkout`

`git restore` and `git checkout` may bring back a committed link at each path they name, or below it. The core finds
each restore place by these rules:

- A glob pathspec counts from its folder before the first glob segment. Glob characters are `*`, `?`, `[`, and
  backslash escapes (`\`).
- A `..` segment after a glob, or leading `:` pathspec magic, counts as the whole worktree.
- `git checkout` counts as the whole worktree, even after `cd`, when it has one operand and no `--`. The same holds
  when no pathspec is left after the core removes the ref before `--`.
- The `-b`, `-B`, `--orphan` and `--detach` forms without a start point are exempt from that no-pathspec rule.
- They lose the exemption when forced by `-f`, in short option clusters too, or by `--force` or a unique prefix of it.
  `--no-force` clears force.
- A start point still counts as an operand.
- `git restore -p`/`--patch` with no pathspec counts as the whole worktree.
- Plain `git restore` and `git restore --worktree` with no pathspec keep their existing checks. Git rejects them
  without writing files.

The core denies a write, redirect, move or copy at or below such a place in another command of the same call. This
holds in every command order.

- The restore's own path operands are exempt. Its redirects are not.
- The next action is "Run the commands separately: restore or check out in one command, then write in the next, so
  the core can follow any link it brings back."

The core reads options by these rules:

- The values of `-s`/`--source` and the checkout ref before `--` are not paths.
- Long options accept unique prefixes from each command's option list. Their values are not paths.
- Ambiguous or unknown long options make the command unknown. So does `--pathspec-from-file`, or a unique prefix of
  it.
- Unknown commands in broad steps still get the broad text scan.
- `git switch` and other git commands that change the worktree stay unknown commands.

#### Folder copies and moves

A recursive copy (`cp -r`, `-R`, `-a`) of a folder, or a folder move, writes its destination folder and everything
below it. A folder move also removes everything below its source.

The core denies a folder transfer when:

- a frozen pattern could match the folder or a path below it; or
- `mayWrite` does not cover every path below it.

The destination gets the contents by these rules:

- A single folder source counts as copied to the destination itself, and into it.
- A source that ends in `/.` or `/`, and `-T`, put the contents in the destination itself.
- To copy a folder next to frozen files, name the new folder in full, such as `cp -r src/a tests/unit/a`.

The core reads whether each source is a folder:

- Copy options `-L`, `-H` and `--dereference` follow source symlinks for this check. The last dereference option
  wins. `-P` keeps the link instead.
- A move renames the link without following it.
- A source that ends in `/.` or `/` also counts as a folder.
- Known files, and links that are not followed, get plain path checks.
- A missing source without a folder ending stays a file only when no earlier command is in the line. Otherwise it
  stays a possible folder, because an earlier command could create it.
- An unreadable source is denied.
- Without a real repository root, sources not known to be files keep the conservative folder checks.

The missing-source rule can deny a safe move into a folder beside frozen files. It can also deny a copy or move to a
new name after an earlier command. Run the commands separately.

A file copy or move writes the destination entry.

- The destination may be a folder on disk, following links, with no `-T`. Then the copy or move also writes
  `<destination>/<source name>` for each source. That path gets the ordinary checks.
- `install` follows the file rule of `cp`.
- The core reads whether each source and destination is a folder through both the logical and the physical `cd`
  folder. It keeps the operand itself as written for the disk check.
- A missing destination counts as a possible folder when an earlier command other than `cd` is in the line. `cd`
  does not count for the destination rule. It still counts for the source rule.
- These destinations keep the plain check:
  - a destination that is a file;
  - a missing destination in a line with no earlier command;
  - any destination in a call without a real root.
- An unreadable destination is denied.

Any word that starts with `-` after the first operand, `--` included, is read both as an option and as an operand.
Such a word makes the copy or move conservative, because some hosts stop reading options at the first operand.

#### Recursive removals and restore places

A recursive removal removes the folder and everything below it. Recursive removals are `rm` with `-r`, with `-R` in
any short-option cluster, or with a prefix of `--recursive`, and `git rm -r`.

The core denies a recursive removal when:

- a frozen pattern could match the folder or a path below it; or
- `mayWrite` does not cover every path below it.

- The core reads whether each operand is a folder, as for a folder transfer. A known file or link gets the plain
  check. `.` and the root count too.
- A `git rm` glob pathspec counts from its folder before the first glob segment. A `..` segment after a glob, or
  leading `:` magic, counts as the whole worktree.
- Recursive `git rm` operands with `..` get subtree checks. The core does not ask the disk whether they are folders.
- The known long options of `git rm` accept unique prefixes and `--no-` forms.
- `git rm` with `--pathspec-from-file` or an unknown long option is an unknown command.
- `rmdir` removes only empty folders. It keeps the plain check.

A `git checkout` or `git restore` place may overwrite every path below it. So may the whole worktree, when the rules
of "`git restore` and `git checkout`" count it.

- The core denies the command when a frozen pattern could match at or below the place.
- For the whole worktree, the core also denies it when `mayWrite` does not match every path.
- A glob place is also denied when `mayWrite` does not cover every path below it. So is a named place that is a
  folder on disk.
- Without a real root, a named place keeps the plain check.
- A glob restore needs `mayWrite` to cover every path below the folder before its first glob. Git also matches the
  pathspec as literal text. Name the files instead.
- Index-only forms (`--staged`, `--cached`) get the same checks.
- Removal and restore subtree checks ignore redundant frozen ancestors.
- Restores also ignore frozen `.git` paths. This does not change the plain target checks.

The core denies Git commands with `GIT_*` assignments. This includes assignments through `env`, and an earlier export
or assignment in the same line.

#### Path spelling and Windows

On Windows, a name with trailing dots or spaces is the same file as the name without them. On every host, the core
checks each path part as written, and with its trailing dots and spaces removed.

- A frozen pattern, or a link made in the same call, that matches either spelling denies the write.
- Both spellings must be allowed for the step.
- A written path part made only of dots and spaces, other than `.` and `..`, is denied.
- A frozen pattern with such a part keeps its spelling as written.
- This can deny a Unix name such as `a.` next to a frozen `a`.
- The fold is text-only. The core checks the extra spelling against frozen patterns and links made in the same call.
  It does not check it against existing links on disk.

With a Windows root, a drive-relative path such as `C:tests`, `C:..\x` or `D:x` is denied in every check. The core
does not know each drive's current folder. A second colon after `X:` makes it ordinary text, so `cargo test a::b`
stays allowed.

Letter case:

- With a Windows root, frozen patterns match a path in any ASCII case. `mayWrite` keeps its case.
- A root on a case-insensitive file system, such as the macOS default, folds ASCII letter case the same way.
- The core does not fold other Unicode case and normalisation differences. The gate's frozen-file check still covers
  them.

On a Windows root, the core denies any unquoted `\` escape in a shell command. Bash and cmd read it differently.

- Quoted `\` paths, and `\` followed by LF, stay allowed.
- Only LF continues a line. With CRLF, bash escapes the CR and starts a new command after LF.
- If tokenisation fails, any visible `\` not followed by LF still triggers this rule.
- The next action is "Quote the word that holds `\`, such as `';'`, or write paths with `/`."

Known gaps: on a Windows host, the core does not follow existing links on disk at all. Short 8.3 names and alternate
data streams (`name::$DATA`) are known gaps too.

#### Limits of the path rules

Path rules are a guardrail against mistakes, not a sandbox. They do not inspect code that a command runs. They do not
infer paths returned by command substitution (`$(...)`) or `mktemp`.

Not built yet: isolation. It needs an OS sandbox.

The path rules accept these limits:

- A scan does not see a recursive delete that does not name `.git`, such as `find . -delete`.
- Runner and broad-scan words that only name `.git` are denied too, such as `--exclude=.git` or `--ignore=.git`.
  Leave them out.
- Runner variables that are not paths are denied too, such as `PATH=$PATH:…` or `--features $F`. So are
  single-quoted variables.
- A folder copy into the worktree root is denied in a broad step, because the root holds `.git`.
- Other cargo plugins are runners.
- Broad disk scans still check quoted patterns. For example, a quoted `src/**/*.ts` is denied when a matching folder
  holds an outside link. Runner scans do not expand quoted patterns.
- A copy source counts as a written path. So `cp -r src dest` with `mayWrite: src/**, dest/**` is denied.
- A copy destination that is a file keeps the plain check, even when an earlier command could replace it with a
  folder.
- The core does not read runner options that name a folder with frozen files, such as `pytest --basetemp=tests`. The
  freeze check reports a changed frozen file when the step is done.
- Broad scans do not expand a final glob segment, such as `python3 gen.py o*`.
- A `git restore` or `git checkout` may bring back a link at a place. The core does not compare runner and
  broad-scan words in the same line with those places.
- A named restore place that is missing on disk keeps the plain `mayWrite` check, even when git brings back a folder
  there.
- Links inside a hard-link source folder get carried-link checks, not hard-link source checks. Real runs also freeze
  the folders of frozen files. So the carried-link check denies a link to such a folder.
- Broad scans do not see links carried by `rsync`, `tar` or other archive tools in the same call.
- Apart from unquoted `\`, the core reads cmd and PowerShell syntax (`%VAR%`, `^`) as bash.
- The Windows unquoted `\` rule also denies shell reads such as `cat src\a.rs`. Quote the path or use `/`.
- On Windows roots, `\*`, `\n` and `\` before a letter stay denied, even in a search pattern such as
  `find . -name \*.rs`. Shell syntax escapes such as `\;`, `\|` and `\ ` are denied too. Quote the word.
- Lookup-only `xcrun --find` and `xcrun -f` keep command position too. So `xcrun --find ditto` and `xcrun -f link`
  are denied.
- Wrappers not on the list, such as `stdbuf`, `doas`, `chroot` and `arch`, do not keep command position in broad
  scans.
- Broad scans do not run the carried-link check on a plain `cp` or `mv` in a line that also has an unknown command.
  An example is `make && cp -a src/a/b top && echo hi > top/up/x`.
- A move through a wrapper or a find action is denied, because it moves links as they are.
- The core does not decode ANSI-C escapes inside `bash -c`, `eval`, backticks or `$(…)` text.
- Unix roots compare frozen paths in the case written. Disk roots canonicalize existing paths.
- In build steps, an unlisted program's own writes are not read. See "Unlisted programs in build steps".
## 9. Statements and the certificate

### 9.1 Refs

The core keeps one set of refs per ticket.

| Ref | Points to |
|---|---|
| `refs/adlc/cert/<ticket id>` | A chain of signed commits, one per statement. Each holds `statement.json` (§9.3). |
| `refs/adlc/reviewed/<ticket id>` | Not built yet. The reviewed commit, so it stays fetchable after a squash merge |
| `refs/adlc/evidence/<shard>/<ticket id>` | Raw evidence as content-addressed files |
| `refs/adlc/runs/<ticket id>` | Not built yet. The state of a run in progress, for resuming on another machine |
| `refs/adlc/remote/<ticket id>/<name>` | One remote decision of the owner (§7.2, "Remote decisions") |

`<shard>` is the first two hex characters of the SHA-256 of the ticket id. A normal clone downloads none of these refs.

Remote decision refs stay on origin as an audit trail. A maintainer may delete them after the run closes. The gate
does not read them: it reads each decision from the statement's evidence (§10, "Remote approvals").

#### The branch mirror

Some remotes refuse every ref outside `refs/heads/*`. A run on such a remote publishes to the branch mirror instead.

- The branch mirror of `refs/adlc/<rest>` on origin is `refs/heads/adlc/<rest>`. Examples are
  `refs/heads/adlc/cert/<ticket id>` and `refs/heads/adlc/evidence/<shard>/<ticket id>`. A remote decision's mirror
  is `refs/heads/adlc/remote/<ticket id>/<name>`.
- Local refs always stay under `refs/adlc/`. Only the name on origin changes.
- A run's publication namespace is `refs/adlc/*` or the branch mirror. `start` chooses it once (§9.3). The run never
  changes it.
- Every statement of the run publishes to that namespace, a person's plan approval included, from any source.
- The mirror holds the same commits as the canonical refs. The trust rules of §9.3 and §10 do not change.
- A normal clone downloads the mirror, because it is under `refs/heads/*`.
- A workflow that runs on every push also runs on the mirror. Teams add `branches-ignore: ['adlc/**']` to such
  workflows. A workflow with a `branches` filter that leaves out `adlc/**` needs no change.
- A local or remote branch named `adlc` blocks the mirror. The probe then refuses.
- The mirror probe uses one ref per remote, `refs/heads/adlc/probe/<key>` (§9.3). It never adds a second one.

A remote that accepts only one branch, such as a session branch, can hold neither namespace. A route that carries the
evidence on the working branch is possible but not built. Its branch tip would be a commit with the change's tree and
the certificate as a second parent. A rebase merge would copy the statement commits to the base branch. On such a
remote, run the agent where origin accepts `refs/adlc/*` or `refs/heads/adlc/*`.

#### The run branch at done

The agent never pushes (§8). So the core pushes the run branch after `done`, and the commits survive when a cloud
container is reclaimed.

- **When.** After each `done` reply of an open run, whatever its result: a pass, a refusal or a wait. Eval runs do
  not push. Other verbs and the turn end do not push.
- **Setting.** `publication.pushRunBranch` (§12) chooses the sessions. `"cloud"`, the default, pushes only in a
  Claude Code cloud session (§8). `true` pushes in every session. `false` never pushes.
- **The cloud check is not proof.** The core finds a cloud session from environment values, which any process can
  set. So the check only decides whether the core pushes. No check, statement or gate treats it as proof of where the
  run took place.
- **Which head.** The core pushes only when origin exists, HEAD is on the run branch, and HEAD differs from the last
  head that the core pushed. So it pushes at most once for each new head.
- **What.** One spec, `<HEAD>:refs/heads/<run branch>`, to every push URL of origin, in either publication namespace.
  No other ref, no `+` spec and no force.
- **Fast-forward only.** When origin's run branch is not in HEAD's history, the core pushes nothing. It never
  replaces origin's branch.
- **Not the default branch.** The core never pushes origin's default branch.
- **Failure.** A push never changes the reply's result. A failure adds `branchPush: {ok: false, message, next}` to
  the reply, and the next `done` tries again. A bad setting adds the same field and pushes nothing.
- **Success.** A push adds `branchPush: {ok: true, head}`. A `done` that pushes nothing adds no field.
- **Time.** Before the push, the core sends the publication time limit, as for evidence publication.

The pinning tests are in [`run_branch_push.rs`](../crates/adlc-core/tests/run_branch_push.rs) and in
[`publication_probe.rs`](../crates/adlc-evidence/tests/publication_probe.rs).

### 9.2 A statement

The shape follows the in-toto statement format, so standard tools can read it:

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

#### Fields

- `result` is `pass`, `fail`, `needs-attention` or `not-run`.
- Only a `not-run` statement carries `reason`. The reason must contain non-whitespace text.
- The review statement lists one entry for every reviewer that ran in any round, sorted by id. When all six reviewers
  ran, it has six entries. This includes reviewers that did not run again after a fix.
- Each reviewer entry holds the counts of that reviewer's findings: `confirmed` and `dismissed` by the verifier,
  `needsPerson` for a dismissed high or critical finding, and `followUps` for low findings (§6, "Review: rounds").
- `followUps` follows `needsPerson`. It is present only when it is more than zero, so a statement written before the
  field existed keeps its bytes. A stored `followUps` of 0 is not canonical.
- Cost, timings and model turns of each step are in the statement's evidence, not in the commit.
- `missingCapabilities` of a `review` or `second-opinion` statement holds at most one family value:

| Value | When |
|---|---|
| `reviewer-other-family` | A reviewer shares the builder's family, or its model is unknown |
| `reviewer-family-proof` | Every reviewer has another family than the builder's, but a family difference rests on a model under a `models.virtualFamilies` prefix |
| `second-opinion-third-family` | `second-opinion` shares a reviewer's family |
| `second-opinion-family-proof` | `second-opinion` shares no reviewer's family, but the builder, a reviewer or `second-opinion` uses a model under a `models.virtualFamilies` prefix |

A `-family-proof` value means that the independence is assumed from the owner's settings. The core cannot see the model
behind a virtual alias.

#### Stored bytes and the chain

- Stored statements use compact JSON in the field order shown, followed by exactly one newline.
- A `not-run` reason follows `result`.
- The core refuses unknown fields and a different byte encoding.
- `previous` is `null` for the root statement. Each later statement names the SHA-256 of the preceding statement's
  exact stored bytes, including its newline.
- A closing statement (`certificate` or `minimal`) must be last. The one exception is a `certificate` that a
  `feedback-round` statement directly follows. Otherwise the check refuses `closing-not-last`.
- A `feedback-round` statement directly follows a `certificate`, passes and has exactly one evidence entry, named
  `feedback-round`. Otherwise the check refuses `bad-feedback-round`.

#### Kinds of statement

The chain has one statement for each checked step that the gate needs:

- `plan-approval`, `test-first`, `base-proof`, `build`, `static-checks`, `mutation`, `review` and `second-opinion`.
- Then `certificate`, which closes the run.

A change with no signal gets one statement of step `minimal`.

A person's feedback round (§6) adds a `feedback-round` statement after the certificate. Its evidence entry
`feedback-round` names the round record. The round's checked steps follow it, and a new `certificate` closes the
chain again. Only a person writes a `feedback-round` statement: another actor's is evidence only, with the reason
`feedback-round-not-by-person` (§9.3).

The chain can also hold a `not-run` statement of step `advisory-check` (§5). The gate accepts it but never requires
it.

The chain can also hold a statement of step `visual-check` from the opt-in pack of §11.2, "Visual-check pack". Its result
is `pass`, `needs-attention` or `not-run`. The gate accepts it but never requires it.

A `not-run-waiver` statement records that a person, or the human gate policy under a person's grant, waived a checked
step that did not run (§7.1, §7.2).

- Its result is `pass`. It never makes the waived step pass.
- Its only evidence entry is `{name: "waived:<step>", digest: <SHA-256 of the waived statement's stored bytes>}`.
- The waived statement comes earlier in the chain, has step `<step>` and has result `not-run`.
- `<step>` is a checked step other than `plan-approval`.
- The chain check refuses any other shape as `bad-waiver`. The `statements.*waiver*` vectors pin it.

#### Eval statements

An eval statement carries `"eval": true` immediately after `step` in its predicate. This includes the closing
certificate.

- Real statements omit the field, so their bytes stay the same.
- An explicit `false` is not canonical.
- A chain must be all eval or all real. Append and chain checks refuse mixed chains.
- A reader that does not know the field rejects it as noncanonical. So it fails closed.

[Eval evidence tests](../crates/adlc-evidence/tests/eval.rs) and `statements.eval-*` vectors cover this boundary.

#### Subject and patch id

- A statement has exactly one subject, named `change`. `subject` ties the statement to the change.
- `gitCommit` and `gitTree` are lowercase hexadecimal object ids of 40 or 64 characters.
- `patchId` is optional. When present, it is a non-empty lowercase hexadecimal string.
- When the caller supplies an expected head digest, the subject must match it. This includes whether `patchId` is
  present.

`patchId` is git's whitespace-exact patch id of the diff between the merge base and the head: `git patch-id
--verbatim`. It needs git 2.39 or later. Only a hand-resolved conflict needs a review of the difference.

- The patch id ignores line numbers and file order. So a clean rebase, or a merge of the base branch, keeps the
  certificate valid.
- The patch id keeps every whitespace byte. So a whitespace-only rewrite of the change gets a different patch id.
- The `patch-id-whitespace.*` vectors pin both rules.

The patch id leaves out run data and nothing else. Run data is a file `.adlc/changes/<run>/<file>`. `<run>` is
this run's ticket id, and it must be safe: ASCII letters, digits and hyphens only. `<file>` is one of:

- `ticket.json`, `spec.md`, `questions.json`, `decision-record.json`, `mutation.json`, `review-verdicts.json`,
  `second-opinion-verdicts.json` or `premortem.json`.
- `review-r<round>-<id>.json`, where:
  - `<round>` is 1 through 255. This is the range of the `u8` round counter, which an owner's granted rounds can
    reach. Round numbers use canonical decimal, with no sign and no leading zero.
  - `<id>` is `accessibility`, `contract`, `correctness`, `security`, `spec-diff`, `tests` or `second-opinion`.

The shared finite exact set is in [`run_data.rs`](../crates/adlc-evidence/src/run_data.rs). Names match byte for byte,
with case preserved. Any other name counts, such as `package.json`, `AGENTS.override.md` or `Spec.md`.

The core leaves out a run data file only when it is absent or mode `100644` on both sides, with no changed descendant
path. All other paths and modes count.

The core leaves out nothing when:

- any symlink in the head tree has an `.adlc` component in its own path or in its target. For this check, the core
  splits both paths on `/` and `\`, trims trailing dots and spaces from each component, and compares ASCII
  case-insensitively.
- the head tree has a gitlink at any path.

A change with nothing left after this exclusion has no patch id. So `verify` fails for every step that requires one.

#### The run-data-reference rule

Run data is a record, not checked code. The common rule `run-data-reference` refuses a changed line outside `.adlc/`
that names `.adlc/changes`. This includes paths split at path separators on one line (§11.3).

The rule excludes these files by name alone, whatever their content:

- lockfile, binary and generated names selected by the secret rules' excludes.
- all `.json` files.

The exclusions include `package.json` scripts, `tsconfig.json`, `.min.js`, `.min.css` and `.map` files. The exact globs
are in the [common rules](../crates/adlc-lint/rules/common.json).

Size limits:

- Text rules do not scan oversized files.
- The core refuses an oversized file only when an error text rule selects its type. Non-lockfile JSON still qualifies
  through `secret-token-format`.
- A pure rename gets no size finding only under one condition. Every text rule that selects the new path also selected
  the source path, with its own test-file flag. Selection does not prove that the base content was scanned.
- A rename to a newly selected type keeps the size finding.
- These limits do not change the patch-id checks.

The rule cannot see:

- a path assembled at run time, or escaped or encoded text.
- a name split inside a component, such as `"c", "hanges"`.
- link spellings that only some filesystems fold, such as short names, stream suffixes or ignorable code points.
- a reference, symlink or helper already on the base. A helper already on the base is a base problem.
- code under `.adlc/`.
- whole-folder reads at build time, such as an embed or glob that never names `changes`.
- multi-line splits.

The last three are kept limits. A line rule cannot see them. Widening the rule to every `.adlc` mention would flag
config reads and teach people to ignore the rule.

These changes raise `trust-root-change` under §5 instead:

- a new helper under `.adlc/`.
- adding a submodule through `.gitmodules`.

#### Record-only fields

The gate does not act on the spec title or the spec's Appendix, including `### Checks`. These ticket fields are
record-only:

- `title`, `request`, `scope`, `size`, `tests` and `links`.
- signal `from` and `reason`.
- decision `question`, `by`, `specSection` and `noChange`.

A schema-valid edit to a record-only field after certification does not fail `verify` on its own. Plan approval still
covers the spec's human sections and decision `id` and `answer`. Signals and steps still add required checks. The
core's planning and freeze checks are separate.

#### Test scope evidence

A `test-first`, `build` or `static-checks` statement with a selected scope has one `test-scope` evidence entry.

- Its digest pins scrubbed raw JSON. For one selected entry it holds `command` and `paths`. For several it holds
  `scopes`, a list of `{command, paths}` in config order.
- The core rebuilds it from the verified frozen config and the changed files, not from a saved choice.
- The core gives a notice naming the step and each command.
- No selected scope means no entry and no notice. Statements for runs without scopes stay unchanged.
- The `static-checks` statement records the scope for its final checked tree, including when it reruns build after the
  tree changes. After a config-only no-test proof, an unchanged tree runs no test and records no scope.
- Post-review full builds and their static checks have no `test-scope` entry.

#### Replaced check evidence

A `static-checks` statement has one evidence entry named `replaced:<pack>/<check-id>` for each check that ran with a
repository override or a package script.

- Its digest pins scrubbed raw JSON evidence with `check` (`pack/check-id`) and `command` strings.
- The entry name contains no command.
- The core gives a notice naming each replaced check.
- The core rebuilds this list from the verified frozen config, the run base and the working tree. It uses the same
  selection rule as the static-check step.
- The run-folder diagnostic record is not evidence input.
- Replacements do not change the result and do not produce a gate warning.

#### Rule pack evidence

A closing statement (`certificate` or `minimal`) has one evidence entry named `pack:<id>` for each active rule pack
(§11.2), sorted by id.

- Its digest pins raw JSON with these fields: `schema` (`adlc.rule-pack/1`), `pack` (the id), `digest` (`sha256:`
  and the SHA-256 of the pack's data bytes) and `source`.
- `source` is `recommended` when the run base's config has no `packs` key. It is `config` otherwise.
- For `storybook`, the data bytes are the pack data, a zero byte and then the run base's `packs.storybook` settings as
  compact JSON. The settings have sorted keys and the defaults filled in, and a missing `test` is `null`. So the
  digest also pins the commands and globs that ran.
- For `visual-check`, the data bytes are built the same way from the run base's `packs.visual-check` settings. A
  missing `stories` or `preview` is `null`, and `masks` is a list. So the digest also pins the capture commands, the
  retakes and the tolerance.
- Each rule that `packs.off` turns off (§11.2) has one entry named `rule-off:<pack>/<rule-id>`, after the `pack:`
  entries. Its digest pins raw JSON with the fields `schema` (`adlc.rule-off/1`), `rule` (`<pack>/<rule-id>`) and
  `reason`.
- An external pack (§11.2) has `source` `external` and the fields `schema`, `pack` and `path`. A valid pack adds
  `version` and `digest`. A refused pack adds `refused`, the reason, and has no digest.
- The digest of an external pack is the SHA-256 over each file of the pack folder, sorted by path, as
  `<path>\n<byte length>\n<bytes>`. The path is relative to the pack folder.
- When a base `REVIEW.md` or one of its imports holds an `adlc-lint` block, the statement also has `pack:team` (§11.3,
  "Team lint rules"). Its `digest` covers each block with its path, and its `source` is `team-rules`, or `off` when the
  run base's config turns team lint rules off.
- The core builds the entries from the config of the run base, never from the working tree.
- The core stores the entries only when it writes a new closing statement. A close that fails leaves no rule pack
  evidence.
- The gate does not act on these entries. They let a reader compare the checks of two passes.

#### Base proof evidence

A `base-proof` statement has `base-proof` evidence (`adlc.base-proof/1`) with these fields:

| Field | Value |
|---|---|
| `base`, `head` | The base and head commits of the proof |
| `command` | The proof command. Several selected commands are joined with ` && ` |
| `scope` | `{command, paths}` for one selected entry, `{scopes: […]}` for several, or null |
| `testPaths` | At most 200 test paths |
| `testPathCount` | The number of test paths |
| `runA`, `runB` | Command exit codes, or null when not run |
| `runC` | Optional. `{"base":<C1 exit>,"withTests":<C2 exit>}`, or null when not run |
| `kind` | `test-report`, `no-test-report`, `no-tests-required` or `config-only-no-test` |

- Raw command output is not in this JSON.
- The statement records a selected `test-scope` entry and notice by the same rule as `test-first`, except for
  `config-only-no-test`, where no test command ran.

`base-proof` and `certificate` statements also carry matching `existing-work` evidence. It is the ticket's
`existingWork` object plus `schema: "adlc.existing-work/1"`, scrubbed through the evidence writer. In a run for
existing work, every checked statement carries the `existing-work` signal.

The [statement vectors](../conformance/vectors/evidence/statements.jsonl) pin `statements.base-proof` and
`statements.existing-work-certificate`.

`test-first` can prove the tests against the run's starting HEAD after `minimal`. Then its passing statement carries
the same `base-proof` evidence:

- `base` is the starting HEAD.
- `head` is the `test-first` subject commit, not the commit saved at `minimal`. This commit supplies the overlaid tests.
- `runC` is null.

The statement is still `test-first`, with its usual subject and freeze checks.

#### Re-freeze evidence

A `test-first` statement that the core records at `build`, after the owner's confirmed re-freeze (§6), carries one
`refreeze` evidence entry (`adlc.refreeze/1`). It has exactly these fields:

| Field | Value |
|---|---|
| `schema` | `adlc.refreeze/1` |
| `reason` | The owner's reason from the unlock, nonblank and at most 2000 bytes |
| `previous` | The subject commit of the `test-first` statement before it |
| `head` | This statement's subject commit |
| `files` | The frozen tests that changed, sorted and unique, at least one |
| `digest` | The change digest of those files between `previous` and `head` |
| `policy` | Only when the human gate policy accepted the change (§7.2, "Decisions after the plan"): exactly `grant`, the id of the run grant, and `diff`, the nonempty diff of `files` from `previous` to `head` that the model approver read, cut at 6000 characters |

The [re-freeze vectors](../conformance/vectors/evidence/refreeze.jsonl) pin the shape. No other statement carries this
entry.

#### Close evidence

An eval run's closing `certificate` or `minimal` statement carries one `eval-record` evidence entry. Its scrubbed JSON
has these fields:

- `schema: "adlc.eval-record/1"`.
- `digest`: the startup config's SHA-256.
- `policies`: the policy-name map from `eval.json`.
- `interventions`: counts at close.

It contains no brief, model reply or key path.

A real run's closing statement carries one `gate-record` evidence entry when the run's base holds a `humanGates`
section (§12), or when the human gate policy decided for the run. Its JSON has these fields:

- `schema: "adlc.gate-record/1"`.
- `counts`: `{person, policy, grant}`. `person` counts the answers by the owner and away answers. `policy` counts the
  answers by the policy without the grant. `grant` counts the answers by the policy that the grant opened. It is
  omitted when zero.
- `decisions`: one `{gate, question, answer, approver, grant}` for each policy decision, in order. A plan approval
  gives one entry for each of its plan-approval gates. `grant` is the id of the grant that opened the decision. It is
  omitted when the grant did not.

A run that holds a grant (§12, "Run grants") also gets one `run-grant` evidence entry on its closing statement. Its
JSON is `{schema: "adlc.run-grant/1", id, grant, signature, commit}`: the grant's id, the grant file, the SSH signature
of a launch grant, and the raw commit of a terminal grant, as text. A terminal grant has an empty `signature`. A launch
grant has no `commit`.

A run without the section and without a policy decision has no `gate-record`, so its statements keep their bytes.
A record without a grant decision keeps the bytes that it had before grants existed.
The [`Record`](../crates/adlc-signals/src/gates.rs) type pins the shape, and the `statements.gate-record` vector pins
the reference.

Each new closing statement also carries one `usage` evidence entry. Its scrubbed JSON has `schema: "adlc.usage/1"` and
the run usage summary.

- If the core cannot build the summary, `usage` is `"unknown"` with a short `reason`.
- If the core cannot store even the fallback safely, or cannot store the blob, close continues without the entry.
- The gate does not check usage blobs for pass or fail.
- `verify --chain` checks each usage entry against the local evidence ref when present. When the local ref is absent,
  it reports `not checked`, but only for well-formed digests (§7.3).
- A retried close reuses the certificate already written for HEAD and stores no new usage blob.
- A signing or statement-append failure after the core stores usage can leave an unreferenced usage blob.

The `statements.eval-record` and `statements.usage` [vectors](../conformance/vectors/evidence/statements.jsonl) pin the
references. The [lifecycle tests](../crates/adlc-core/tests/full_lifecycle.rs) check the stored records and their
digests.

#### Finding fingerprints

A fingerprint names one kind of finding with structured fields only. A real run's closing statement carries one
`findings` evidence entry when the run has at least one fingerprint. A run without one, and an eval run, has no entry,
so its statement keeps its bytes.

The entry's JSON is `{"schema": "adlc.findings/1", "fingerprints": [...]}`. Each fingerprint has these fields:

| Field | Value |
|---|---|
| `id` | `fp:` and the first 16 hex digits of the SHA-256 of `kind`, `category`, `bucket` and `check`, joined by NUL bytes. A null `check` is an empty field |
| `kind` | `review` or `mutation-survivor` |
| `category` | For `review`, the reviewer id. For `mutation-survivor`, the mutation rule id |
| `bucket` | The nearest folder above the path, below the repository root, that holds `Cargo.toml` or `package.json` in the certified tree. Without one, the path's parent folder. `/` separators, `.` for a file at the root |
| `check` | For `review`, the learnable advice rule next to the finding, as `<pack>/<rule>`. Otherwise null. See the rules below the table |
| `outcome` | `confirmed` or `refuted` for `review`, from the verifier verdict. `survived` for `mutation-survivor` |
| `severity` | The highest severity of the counted findings. Only `review` has it |
| `count` | The number of findings or mutants with this `id` and `outcome`. At least 1 |

- The core builds the entry at close from the verdicts of `review` and `second-opinion` and from the mutation result.
  It does not call a model.
- The check of a review finding comes from the run's last static-check lint report, `lint.json`. It is the
  learnable `advice` finding at the same path within 3 lines of the finding's line. The nearest line wins, then the
  lower check. A missing or unreadable report names no check and never blocks the close.
- A **learnable** rule is an `advice` rule of the lint data of a built-in language pack, named
  `<language>-lint/<rule>` as in `packs.off` (§11.2). An `error` rule and a floor rule (§11.2) are never learnable. Nor is
  a rule with a key that a team lint block cannot copy.
- A low finding without a verdict has no fingerprint. A path with `..` or a control character has none.
- The entry holds no finding text, line, finding id, command or model output.
- `category`, `bucket` and `check` are at most 200 bytes and have no control character. Each `id` and `outcome` pair
  is unique. The fingerprints are sorted by `kind` (`review` first), then `category`, `bucket`, `outcome`
  (`confirmed`, `refuted`, `survived`) and `check` (null first).
- The core stores the entry like `gate-record`, through the evidence writer. The gate does not act on it.

The `statements.findings` [vector](../conformance/vectors/evidence/statements.jsonl) pins the reference. The
[fingerprint vectors](../conformance/vectors/evidence/findings.jsonl) pin the ids, the record rules, the checks and the
clusters of `learn report` (§7.1).

#### A clean tree at start

Signal-driven `start` requires a clean working tree before it records the run's starting HEAD. The start check uses
the same rules as the statement check below.

- A dirty tree refuses `uncommitted-changes` before the core creates any run folder. The next action is to commit the
  changes, then call `start` again (§7.2).
- The core takes no snapshot.
- `minimal` requires a new committed change after the starting HEAD. So committing pre-start work before retrying
  `start` cannot satisfy `minimal`.
- A run for existing work measures from the merge-base and never takes the `minimal` path.
- Work brought back after start still counts as the run's change, for example by a stash pop or cherry-pick. The core
  cannot tell it apart.
- Run files left untracked by a stopped run count as changes, for example under `.adlc/changes/<run>/`. Commit or
  remove them before start.
- `start` accepts untracked files that the [ignore baseline](#the-ignore-baseline) saves. These include files that
  only `.git/info/exclude` or `core.excludesFile` hides.

#### A clean tree for statements

The core writes a checked-step or closing statement only from a clean working tree. A clean tree has no tracked changes
and no untracked files.

- Before a checked-step or minimal check, the core requires a clean tree and records HEAD.
- After the check, the core refuses a changed HEAD or a dirty tree before it writes a statement. This holds even when
  the check itself reports failure.
- Plan-approval statements, not-run statements and non-signal-driven step tables are exempt. Planning checks keep
  their exemptions.

What counts as a change:

- Run state under `.git/adlc-next` does not count.
- Files under `.adlc/changes/<run>/` are not exempt.
- Only committed `.gitignore` files in the superproject exempt ignored files from changes.
- Clone-local `.git/info/exclude`, `core.excludesFile`, `core.ignoreCase` and untracked `.gitignore` files cannot exempt
  changes. The ignore baseline below is the only exception: it exempts files that existed at `start`, while their bytes
  stay the same.
- An untracked `.gitignore` in a non-ignored directory is itself a change, even when it ignores itself.
- The core matches ignore file names case-insensitively. An untracked ignore file under any case is a change.
- The core does not read ignore files inside ignored directories.
- Submodule changes count, whatever the configured ignore settings.

The core tests exercise this working-tree rule. The statement vectors check the stored bytes without a repository.

#### Submodules in the clean check

The core applies the same rules inside each initialized submodule. It uses the submodule's own trusted reader and
filter blanks.

- Superproject status uses `--ignore-submodules=dirty`, so git never starts a child inside a submodule. The core checks
  each indexed gitlink itself.
- A missing folder is a status change.
- An empty uninitialized folder passes.
- A nonempty folder without `.git`, or a non-directory at a gitlink, refuses `uncommitted-changes`. The next action
  names removal or `git submodule update --init -- <path>`.
- The core prefixes nested paths with their submodule path.
- Nesting beyond eight levels refuses `evidence`. The next action names flattening the submodules.

#### The ignore baseline

Files can exist before a run that git hides but the clean check counts. Two kinds are common:

- A self-ignoring ignore file that a harness writes, for example OpenCode's `.opencode/.gitignore`.
- An owner's file that only a clone-local source hides: `.git/info/exclude` or `core.excludesFile`.

So `start` saves a baseline in the run folder, as `ignore-baseline.json`. It holds:

- each untracked ignore file at the top level, and each untracked file that those files hide;
- each untracked file that only a clone-local source hides, with the name of that source. The core asks git with the
  owner's own settings, as the run-documents check does.

Rules:

- For each file, the baseline holds a hash of the file's kind, execute bit and bytes.
- `start` accepts what it saves. The start reply's `notice` names the accepted files that only a clone-local source
  hides.
- A later check of the run's branch exempts a saved file only while its hash is unchanged.
- Each file that a saved ignore file hides still counts when it is new or its hash changed.
- A new or changed untracked ignore file counts as a change.
- After `start`, the core does not read clone-local sources again. A file that is new after `start` counts, even when a
  clone-local rule hides it.
- Files under `.adlc/changes/` are never saved. An untracked folder that holds its own repository is not saved either.
- A refusal names the clone-local source next to a listed path that only that source hides, for example
  `bin/x.mjs (ignored only by .git/info/exclude)`.
- A file whose deciding rule is in a committed ignore file is not saved and does not count. Git's last matching rule
  decides, so a deeper untracked file can still claim it.
- The core reads each Git path as data, never as a pattern. It lists folders with literal pathspecs. It sends each
  path to `git check-ignore` as `./<path>`, so a name such as `:foo` is not read as pathspec magic.
- Each record from `git check-ignore` must answer a path that the core sent, in the order sent, with all four fields.
  Each path from a listing must be relative, with no empty, `.` or `..` part. Other output refuses `evidence`.
- A path or ignore rule that cannot be represented as UTF-8 refuses. The core does not check it under a different name.

Limits of one baseline read:

| Limit | Value | When it is passed |
|---|---|---|
| Saved files in total | 20,000 | Refuses `uncommitted-changes` |
| Paths in one Git listing | 200,000 | Refuses `uncommitted-changes` |
| Output of one Git command | 32 MiB | Stops Git and refuses `uncommitted-changes` |
| Folder names in one folder listing | 16 KiB | Splits the listing into more commands |

- The saved-files refusal names the ignore files and the clone-local sources.
- Each `uncommitted-changes` refusal for a limit asks the owner to remove the hidden files, or to move the rules to a
  committed `.gitignore`.
- The core streams file hashes without loading whole files.
- A run without the baseline file, or with an unreadable one, exempts nothing. A core that does not know a field of the
  file cannot read it, so it uses the strict rule.
- Submodules keep the strict rule.

Known limit: any file that exists before `start` and that an ignore file or a clone-local source hides passes. This
includes a file or a rule that an agent wrote before the run began.

#### Git settings for the clean check

Every clean-check read pins `core.checkStat=default`, `core.trustctime=true` and `core.ignoreStat=false`. On Unix, it
also pins `core.fileMode=true` and `core.symlinks=true`.

- The core reads the owner's `core.autocrlf` once per level and pins it on reads.
- At top level, the core refuses `core.worktree` and names unsetting it as the next action. The exception is a git
  directory under another git directory's `modules` folder.
- In a recursive submodule check, the submodule's resolved top-level folder must still equal the submodule folder.

#### Flagged index entries

Skip-worktree and assume-unchanged paths are flagged paths. For a flagged path present in the working tree, the core
and the signal diff share one comparison with the indexed blob. It compares type, mode and raw bytes, without clone
conversion.

| Index mode | What matches |
|---|---|
| `100644`, `100755` | A regular file. On Unix, the owner execute bit must match the mode. |
| `120000` | A link whose text equals the blob. On Windows, a regular file with those bytes also matches. |
| `160000` | A directory whose HEAD equals the indexed commit, checked recursively |

An uninitialized folder at a `160000` entry is checked by the submodule rules above.

- When the owner's system or global `core.autocrlf` is true, LF-to-CRLF checkout bytes without NUL also match for
  regular files.
- A mismatch refuses, even when git status hides it.
- Matching flags alone do not prevent reading the diff.
- Absent skip-worktree entries pass only with `core.sparseCheckout` enabled. Other absent flagged paths refuse.
- Absent sparse-checkout entries keep their indexed diff content.
- Index and gitlink paths keep their bytes on Unix.
- Windows refuses non-UTF-8 paths. The next action names renaming them to UTF-8 before retrying `done`.

### 9.3 Signing

#### Eval signing

Eval mode never uses the owner's key. `Signer::Eval` signs with the configured eval key. When no eval key is
configured, it leaves the statement unsigned.

- The author and committer are `adlc-next eval <eval@adlc-next.invalid>`.
- The trailers are `Adlc-Signer: eval` and `Adlc-Actor: eval`.
- Every eval signature outcome and the chain summary are `eval`, never `certified`.

A real run accepts only a real chain. Its plan approval must be a `person` approval, or an express approval where it is
allowed (§6). The `signing.identity.eval-approval-never-certified` vector pins this identity rule.

#### Who signs

Whoever ran a step signs its statement. The signature shows who ran the step. It does not prove that the step ran
correctly.

The gate decides by identity, not by a list of keys. A policy names who may certify. For example: everyone whose
committer email is in the organisation's email domain. The project stores no keys, in the repository or anywhere else.

- Each statement commit is signed with the signer's normal git signing key, GPG or SSH. The git host already holds
  that key.
- The commit's own signature is the statement's signature. There is no separate signature file.
- The gate asks the host's API whether the commit's signature is verified. It then checks that the verified committer
  email is in the allowed domain.
- This works for commits that only a `refs/adlc/...` ref reaches. It needs only a read token in CI.
- The first supported host is GitHub. Another host needs its own verification adapter.
- GitHub verification uses the commits API with only `contents: read`. An unexpected status, payload or commit SHA
  fails closed.
- A read token is never stored in statements or logs.
- Statements do not use Sigstore keyless signing. Its public logs record the signer's email for every statement.

#### Allowed signers

- An allowed email has exactly one `@`, a non-empty local part, and an exact, case-insensitive domain match.
  Subdomains, look-alikes and trailing dots do not match.
- Policy domains are lowercase ASCII. `github.com` and its subdomains cannot be allowed.
- `verified: true` alone is never enough. A host-signed commit with a noreply email is evidence only.
- The gate checks the email domain only, with no membership check. A person who leaves can certify until their address
  is removed from their host account. Removing it is part of offboarding.
- A statement from someone the policy does not allow is evidence only, for example an outside contributor. The change
  is not certified until a maintainer runs the review and signs.

#### Outcomes

- The outcomes are `certified`, `evidence-only`, `unsigned` and `eval` (§7.5).
- Unsigned mode is available and always reported. An unsigned chain needs no host token.
- Every statement must be certified to certify a chain. A mixed chain is evidence only.

#### Actors and approvals

- Each statement commit carries `Adlc-Actor: run`. A statement written by an owner's approval carries
  `Adlc-Actor: person` instead. This is an owner approval.
- An owner approval also carries `Adlc-Approval-Source: terminal`, `chat`, `remote` or `prompt`, before
  `Adlc-Signer`. Agent-relayed approval uses `chat`. An approval from a remote decision (§7.2) uses `remote`. A plan
  approval from the harness's native question prompt (§8) uses `prompt`. An owner approval without this trailer is
  from the terminal.
- The sources `terminal` and `chat` are a record. The gate accepts both. The gate accepts `remote` only with a remote
  decision that holds (§10, "Remote approvals"), and `prompt` only where the trusted base allows it (§10, "Prompt
  approvals").
- When the same owner already approved the same plan with the same checks and the same signals, the existing statement
  and its first source stay.
- The run log also gets a `plan-approved` event with `source`, `commit`, `planCommit` and `digest`. `planCommit` is
  the repository HEAD at approval (§4).
- A `plan-approval` without exactly one `person` actor is evidence only (`approval-by-run`).
- Approval binds the ticket, the preceding statement, and three evidence entries, in this order:
  `{name: "approved-plan", digest: Covered::hash()}`, `{name: "approved-checks", digest: <checks digest>}` and
  `{name: "approval-schema", digest: "adlc.approval/3"}`. Changed covered text voids the approval.
- The `approval-schema` entry names the schema of the `approved-plan` digest (§4, "Approval schema"). Its `digest`
  field holds the schema name, not a hash.
- The checks digest is [`checks_hash`](../crates/adlc-ticket/src/approval.rs) of `spec.md` at approval. It is SHA-256
  over `adlc.approved-checks/1`, the number of checks, and each check's number and command in number order. Each part
  is prefixed with its length.
- An approval from a remote decision has a fourth entry, `{name: "remote-decision", digest: <record digest>}`. The
  record is strict JSON in the run's evidence ref: `schema` `adlc.remote-record/1`, the decision's `id`, and the
  decision file and its signature as text in `decision` and `signature`.
- An approval written before `approved-checks` existed has only `approved-plan`. An approval written before
  `approval-schema` existed has `approved-plan` and `approved-checks`. Both older shapes stay valid. Any other evidence
  shape is not a plan approval of the current text.
- The approval's `signals` field records the run's signals at approval. These are the signals that the approval
  covers. An existing-work approval always records `existing-work`.
- An older approval records only `existing-work`, or no signal. So it covers no `trust-root-change` or
  `sensitive-code` signal (§10, "Signals after approval").

A `not-run-waiver` carries `Adlc-Actor: person` and `Adlc-Approval-Source: terminal`. The owner's signer signs it, as
for plan approval.

- The core refuses to write a waiver with any other actor, except `eval` in an eval run and `policy` with
  `Adlc-Approver: model`.
- A waiver without exactly one `person` actor is evidence only (`waiver-not-by-person`), unless the verifier allows
  policy waivers. The gate allows them only when the trusted base and the run's valid grant open `waiver` or
  `waiverNotBuilt` (§10, "Waived steps").
- A policy waiver (§7.2, "Decisions after the plan") carries `Adlc-Actor: policy` and `Adlc-Approver: model`, with no
  approval source. The run's signer signs it.
- An express or run waiver does not exist. The express lane never waives a step.

A `feedback-round` statement also carries `Adlc-Actor: person` and `Adlc-Approval-Source: terminal`, `chat` or
`remote`. `chat` is a click on the core's page (§7.2, "Feedback rounds from chat"). The owner's signer signs it. The core refuses to write one with any other actor. One with another actor is evidence only
(`feedback-round-not-by-person`).

A policy approval (§6) carries `Adlc-Actor: policy`, then `Adlc-Approver: rules` or `Adlc-Approver: model`, before
`Adlc-Signer`. It has no approval source. The run's signer signs it.

- `rules`: the rules settled every gate. `model`: the model approver approved after the rules, because the run's
  grant opened a gate (§7.2, "The model approver").
- A missing, unknown or repeated `Adlc-Approver` names no approver.
- The core writes `policy` only for a decision of the human gate policy. It never writes `person` for one.
- A policy approval is evidence only (`approval-by-policy`), unless the verifier allows it. The gate allows it only
  when the base policy lets the rules settle every plan-approval gate of the change, or the run's valid grant opens
  it (§10, "Human gate decisions").
  `verify --chain` and the core's own summary apply the same rule to the run's base config and its policy file.

An express approval (§6) carries `Adlc-Actor: express` and no approval source. The run's signer signs it.

- It is evidence only (`approval-by-express`), unless the verifier allows express approvals. Then the verifier judges
  it like an owner approval.
- The gate allows express approvals only with `gate.allowExpress` (§10).
- `verify --chain` and the core's own summary read that key from the config at the run's base commit. They never read
  it from the working tree.

An existing-work owner record is a snapshot that the run recorded. It is not host verification of approvers.

- It claims a GitHub read of approving reviews of `H` at `readAt`. It does not claim authorship, code reading or
  current approval.
- A forged environment or local state can lie. Signatures attest to the record's signer, not to its truth.
- Owner kind never relaxes a check. An owner approval of the as-built plan is always required.

#### Local approval check

On the owner's machine, git-mode approval checks only the signature shape, not the signature itself. The commit must
have exactly one `gpgsig` header (`gpgsig-sha256` in a SHA-256 repository).

- The header must be in the commit's header block.
- The header must start with a PGP or SSH signature armor line.
- The check does not run a local signature verifier or load keys.
- Only the host check counts for certification.

#### Publication

The core stages a step's statements locally. It publishes the run's differing refs together in one atomic push per
destination. This lets the host see each statement commit and record its verification before certification.

Publication runs:

- at `start`.
- during an owner's approval.
- at most once per `done`, when the step is checked, the refs changed, unpublished local refs remain, or the run waits
  for the owner.
- at close.

Rules:

- Run state records the last successfully published ref tips. A failed publication leaves them unchanged, so unchecked
  retries still publish.
- A checked step's retry still attempts publication.
- Unchanged refs need no push.
- Publication pushes each local `refs/adlc/…` ref to its name in the run's publication namespace (§9.1).
- A failed push names the refs that origin refused and their ref family, after git's own output. When git names no
  single ref, every ref in the push counts as refused. When a refused ref is under `refs/adlc/`, the refusal says that
  origin must accept pushes to `refs/adlc/*`. When a refused ref is under `refs/heads/adlc/`, it names
  `refs/heads/adlc/*`.
- The core only fast-forwards a branch mirror. It never forces one. When origin's mirror is not an ancestor of the
  local ref, publication pushes nothing. The refusal names the mirror and both commits. Its next action is to check
  who moved the mirror, and to delete it on origin only when its commits are obsolete.

#### The publication probe

Some remotes accept the run branch but refuse other refs. A git proxy that allows one branch is an example. The
publication probe finds this before planning starts.

- The probe reads each push URL of origin with `ls-remote`.
- `<key>` is the first 16 hex digits of the SHA-256 of origin's push URLs, one per line. A remote has one probe ref,
  so probes never pile up.
- It pushes `HEAD` to `refs/adlc/probe/<key>` with the publication pins and a force-with-lease. The lease names the
  object that the `ls-remote` read found at the ref, or no object when the ref is absent. When the push URLs of origin
  hold different objects there, the probe forces its own ref. Then the probe deletes the ref.
- It does not use `git push --dry-run`. A dry run never reaches the server's ref rules.
- Each git call has 30 s. The core kills git when the limit passes.
- The probe writes no local ref.
- The probe tries to delete its ref after every push, also when the push was refused or did not finish. It tries
  once. When origin keeps the ref, the probe result names the ref once and says that it is harmless: it holds one commit
  and no run reads it. The result asks for no action. The next probe of that remote updates the kept ref and adds no
  second one.
- The core keeps the result of an accepted probe, and of a mirror probe, in
  `<git common dir>/adlc-next/publication-probe.json`. The file holds `<key>` and the time. A refused, unreachable or
  kept-ref result is never kept.
- `start` reuses that result for 10 minutes when `<key>` matches. It still reads origin with `ls-remote`, so the
  stale-base check keeps its data, but it pushes nothing. A missing, unreadable, older or non-matching result means
  `start` runs the full probe. A changed push URL changes `<key>`, so it invalidates the result. A kept mirror result
  does not apply when the config turned the mirror off.
- `init` and doctor never reuse the result. They probe in full and replace it.

`start` runs the probe at its publication point when origin is configured, also when the run has no refs yet:

- When origin refuses the probe push, and the branch mirror is allowed, the probe pushes a parentless commit with the
  empty tree to `refs/heads/adlc/probe/<key>`, with the same pins and a force-with-lease. Then it deletes that ref. A branch push can start
  push-triggered workflows, and they read the pushed tree, so the mirror probe never pushes `HEAD`.
- The branch mirror is allowed unless `.adlc/config.json` in the working tree sets `publication.branchMirror` to
  `false` (§12).
- When origin accepts the mirror probe, the run's publication namespace is the branch mirror (§9.1). The `start` reply's
  `notice` says so, and names `publication.branchMirror` to turn it off.
- When origin refuses both probes, or refuses the first probe and the branch mirror is not allowed, `start` refuses with
  `publication-refused` for the owner. The refusal names `refs/adlc/*` and the fix. When the probe tried the mirror,
  the refusal also names `refs/heads/adlc/*`. When the config turned the mirror off, the next action also names
  `publication.branchMirror`.
- When origin keeps the mirror probe ref, for example because a ruleset blocks its deletion, the run still uses the
  mirror. The notice names the kept ref.
- When the mirror probe does not finish in time, the run stays on `refs/adlc/*`.
- A run that already published under `refs/adlc/*` never moves to the mirror. `start` refuses instead.
- A run branch named `adlc` or under `adlc/` refuses with `publication-refused` when the run would use the mirror. The
  next action is to rename the branch.
- When git cannot read origin, or the probe does not finish in time, `start` goes on. The first push that needs origin
  reports the error.
- When a push URL uses SSH, `start` does not run the probe. So `start` never runs the SSH command.

Doctor runs the probe for every push URL, SSH URLs included (§7.1). It reports an origin that git cannot read as
missing. So doctor covers both cases that `start` skips.

When `start` skips the probe, the first failed publication push still names the refused refs and the `refs/adlc/*`
family, as described above.

Limits:

- A push is atomic per destination only. A destination's `receive.hideRefs` or `transfer.hideRefs` rejects a hidden ref
  outside git's ref transaction, so the push's other refs can still update.
- A remote with several push URLs gets one push per URL, one after another. A failure at one URL does not undo the
  push to an earlier URL.

#### A stale default branch at `start`

The run base comes from the local ref of origin's default branch, for example `refs/remotes/origin/main`. That ref can
be behind origin when the clone did not fetch. The run base would then count merged commits as part of the change.

- The probe's `ls-remote` also reads origin's branch for that local ref, for example `refs/heads/main`. `start` makes
  no other network read for this check.
- When origin's tip differs from the local ref, `HEAD` contains it, and the local ref does not, `start` refuses with
  `stale-base`. The refusal names the local ref and both commits. Its next action is `git fetch origin`, then
  `start` again.
- `start` never moves the run base to origin's tip by itself.
- An open run with no commits past its base moves to origin's tip with `rebase` (§7.2, "Move a run onto a newer
  base").
- When the probe does not read origin, for example for an SSH push URL, `start` keeps the local base. The reply's
  `notice` says that the base may be stale and names `git fetch origin`.
- When the run base does not come from a ref of origin, `start` does not check it.

#### A shallow clone at `start`

A shallow clone can lack the history that joins the run branch to origin's default branch. `start` never fetches that
history by itself, so it makes no network read for it.

- `start` reads `git rev-parse --is-shallow-repository` before it looks for the run base.
- In a shallow clone, every `git merge-base` failure refuses with `signals-diff`. The message says that the clone is
  shallow. The next action is `git fetch --unshallow origin`, then `start` again.
- A shallow clone with origin and no local ref of origin's default branch refuses in the same way.
- A shallow clone that holds the merge base starts as a full clone does.
- Without origin, or in a full clone, a missing local ref of origin's default branch keeps `HEAD` as the run base.

#### A run base that is the run branch

A single-branch clone, such as `git clone --depth 1 --branch <branch>`, sets `refs/remotes/origin/HEAD` to the cloned
branch. If that branch is also the run branch, the run base is the run's own tip, and the run would see no change.

- When the local ref that gives the run base names the run branch, and `remote.origin.fetch` has no pattern with `*`,
  `start` reads origin's default branch with `ls-remote --symref`. It refuses with `base-is-run-branch` unless origin
  names the run branch as its default branch. An unreadable origin, an SSH push URL and push URLs that disagree all
  refuse. The clone does not know origin's default branch.
- Its next action reads origin's default branch with `git ls-remote --symref origin HEAD`. Then it runs
  `git remote set-branches --add origin <default>`, `git fetch origin <default>` and
  `git remote set-head origin --auto`, then `start` again. In a shallow clone, the fetch adds `--unshallow`. To track
  every branch instead, it names `git remote set-branches origin '*'`.
- A clone that tracks every branch is not refused, because origin's default branch can be the run branch.
- `git fetch --unshallow origin` alone does not fix this refusal. The clone must also track the default branch.

#### The run branch

At close, the push also sets `refs/heads/<run branch>` to the certified commit. The exception is when origin's default
branch is the run's branch.

- Earlier publications never push the branch. The exceptions are team review (§6) and the `approveElsewhere` packet
  field (§7.2). Each pushes the branch fast-forward only, to the plan commit.
- Run state's published tips cover only `refs/adlc/…`.
- The core never forces the branch.
- Origin's branch can exist without being contained in the certified commit. Then publication pushes nothing and names
  the conflict.
- A rebase changes the certified change. So the owner either replaces origin's branch by hand, or starts a new run on a
  new branch.

The core reads the default branch from two sources:

- `refs/remotes/origin/HEAD`.
- each push URL's HEAD, with `ls-remote --symref`.

Either source counts. If any of them names the run's branch, the core leaves the branch out of every push. A failed
query refuses publication before anything is pushed.

#### Trusted git for publication

Publication's remote queries, config preflight, `ls-remote` and push use trusted git with its filtered PATH. They do not
use git from the clone. The core keeps the owner's environment and system and global config.

Publication pins:

- `GIT_ALLOW_PROTOCOL=file:git:http:https:ssh`.
- `protocol.ext.allow=never` and `protocol.fd.allow=never`.
- `core.hooksPath` to the null device.
- `push.gpgSign=false`.
- `GIT_TERMINAL_PROMPT=0` and `GCM_INTERACTIVE=never`.

Rules:

- Push uses `--no-recurse-submodules`, `--no-verify` and the existing atomic ref list.
- Publication disables config-defined hooks (`hook.<name>`) from every config scope.
- Local push and ref-query destinations use the trusted git's `receive-pack` and `upload-pack`. They run with hooks
  disabled, including their config-defined hooks (`hook.<name>`). They also run with `core.alternateRefsCommand`
  empty, `receive.denyCurrentBranch=refuse` and `receive.autogc=false`.
- The core resolves all push URLs first. A remote that mixes local and network URLs refuses. The next action names
  using one kind of push URL before retrying.

#### Trusted git for evidence writes

Local evidence writes use trusted git with its filtered PATH (§7.3, trusted programs). They do not use git from the
clone. These writes are `hash-object -w`, `mktree`, `commit-tree`, `update-ref` and the other evidence commands that are
not object reads or publication.

Each write runs with the object-reader pins (§7.3). Examples are `core.hooksPath` and `core.fsmonitor`. It also
disables config-defined hooks (`hook.<name>`) from every config scope. It clears the environment, then keeps only what
identity and signing need, such as `HOME`, `GNUPGHOME`, `SSH_AUTH_SOCK` and the `GIT_AUTHOR_*` and `GIT_COMMITTER_*`
identity.

Before each write, trusted git reads these keys from every config scope, including included files:

- `user.name`, `user.email`, `user.signingKey` and `user.useConfigOnly`.
- `author.name`, `author.email`, `committer.name` and `committer.email`.
- `gpg.format`, `gpg.program`, `gpg.<format>.program` and `gpg.ssh.defaultKeyCommand`.

The write gets them in the same order, so clone config still overrides global config. No other key from system or
global config reaches the write.

Limits:

- A build runs project code that can write `.git/config`. So before a signed write, trusted git refuses these keys in
  clone-local or worktree config, including included config files:
  - `gpg.program` and `gpg.<format>.program`, when the value is a path.
  - `gpg.ssh.defaultKeyCommand`, with any value.
- The error names the key and the next actions of clone-local config: move it to global config, optionally under
  `[includeIf "gitdir:<clone>/"]`, or remove it with `git config --local --unset-all <key>`.
- A signing program from global or system config runs. A bare program name in any scope resolves on the filtered PATH.
- Eval signing pins its own `ssh-keygen` and key, so clone config cannot change the eval signer.

#### Clone-local config

A build runs project code that can write `.git/config`. So clone-local config counts as the change's config.

Before publication, the core refuses these program keys in clone-local or worktree config, including included config
files:

- `credential.helper` and `credential.<url>.helper`.
- `core.sshCommand`, `core.gitProxy` and `core.askPass`.
- `remote.<name>.uploadpack`, `remote.<name>.receivepack` and `remote.<name>.vcs`.

The core compares section and key without case, but keeps the subsection as written. The error names the key and two
next actions:

- move it to global config, optionally under `[includeIf "gitdir:<clone>/"]`.
- or remove it with `git config --local --unset-all <key>`.

The core also refuses these TLS and proxy keys in clone-local or worktree config, including through includes. They
change TLS or proxy handling for credentials. The error names the same next actions.

- `http.sslVerify`, `http.sslCAInfo`, `http.sslCAPath`, `http.proxy` and `http.curloptResolve`.
- their `http.<url>.<key>` forms.
- `remote.<name>.proxy`.

These stay allowed:

- all refused keys, when set in global or system config.
- `GIT_SSH_COMMAND` and `GIT_SSH`. They are the owner's settings.
- `url.*.insteadOf` and `pushInsteadOf`. They count like `remote.origin.url`. The protocol allow-list stops program
  transports reached through them.
- `http.<url>.extraHeader`, for CI checkouts.

### 9.4 Raw evidence

- The evidence ref holds content-addressed files: review packets, reviewer answers, transcripts, screenshots, test
  output summaries and lesson records.
- The core never stores a copy of a diff. A statement names the commits. Its ref pins the reviewed commit.

#### Scrubbing

The core scrubs text evidence before it writes it. First, it replaces known secret values from `AI_GATEWAY_API_KEY`,
`ADLC_JUDGE_API_KEY`, `GITHUB_TOKEN` and `GH_TOKEN` with `[redacted]`. This comes before pattern matching, so a pattern
cannot leave a fragment of a known value.

Then the core redacts:

- Private-key blocks: a `-----BEGIN` line whose label contains `PRIVATE KEY`, such as PEM and PGP keys, including an
  unterminated block.
- `Authorization:` header values.
- `Bearer` values.
- Prefixed tokens, by the rules below.
- JWTs: three non-empty base64url segments, with the header starting `eyJ`.
- key values and URL credentials, by the rules below.

Prefixed tokens:

| Source | Prefixes |
| --- | --- |
| GitHub | `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_`, `github_pat_` |
| GitLab | `glpat-` |
| AWS | `AKIA`, `ASIA` |
| Google | `AIza` |
| npm | `npm_` |
| Model providers | `sk-` |
| Payment providers | `sk_live_`, `sk_test_`, `rk_live_`, `rk_test_` |
| Slack | `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, `xoxs-` |

- At least 16 letters, digits, `_`, `-` or `.` follow the prefix. A full stop at the end is not part of the token.
- The prefix starts at a boundary: the start of the text, or after a character that is not a letter, a digit, `_` or
  `-`. An escape such as `\n` and a percent-encoded byte such as `%3D` also count as a boundary.
- So a bare prefix, a short name such as `ghp_cache`, and a prefix inside a longer word stay.

Key values:

- The core redacts quoted or unquoted values after `token`, `secret`, `password`, `passwd`, `api_key`, `api-key`,
  `apikey`, `private_key`, `credential` or `credentials`.
- `key=value` and `key: value` forms match. `=>`, `:=`, `?=` and `+=` also separate a key and value.
- `==` and `===` count as comparisons only when whitespace follows them. Unspaced values redact under the usual value
  rules.
- `::` and type annotations without assignment do not match. After an unquoted key and `:`, a type is `&str`,
  `String`, `Option<…>`, a primitive name such as `u128`, `bool` or `string`, or a name with a capital first letter.
  A type ends the text or comes before one of `<,)>;|[&` or a spaced `=`. So `token: string;`, `api_key: u128)` and
  `password: &Secret = x` stay. A quoted key, as in `"password": string`, has a value, not a type.
- After `=>` and whitespace, a plain name of letters and underscores is code, as in `password => action`.
- A key name may end a longer name. So names such as `OPENAI_API_KEY`, `client_secret`, `GITHUB_TOKEN`,
  `DB_PASSWORD`, `dbpassword` and `accessToken` count.
- A name that goes on after the key name is not a key, for example `tokenizer`, `password_policy` or `tokens`.
- Bare token prefixes are not secrets.
- Header names, `Bearer` and these key names are case-insensitive.

Typed assignments (`key: Type = value`) match under these conditions:

- The type is a run without whitespace, quotes, `=`, `,`, `;`, `)`, `{` or `}`, with balanced angle brackets.
- A single `=` follows the type, with whitespace before it and whitespace or a quote after it. A quote directly after
  `=` also matches.
- If the typed value does not match, the ordinary field rule applies.

Values:

- An unquoted key value or `Bearer` value must have at least six characters, a digit, or one of `-_./+=~`.
- Quoted values always count.
- Unquoted values end at whitespace, a comma, a semicolon, `}`, `]`, `)`, or either quote. The terminator stays.

URL credentials:

- In `scheme://[user]:value@host`, the core replaces `value` with `[redacted]`. The user may be empty.
- In `scheme://user@host`, the core redacts the entire user only when it has at least 16 characters. Shorter service
  users stay.
- Prefixed tokens still redact under their own rules.

#### Other evidence rules

- Text evidence must be UTF-8.
- Screenshots keep their bytes. The core refuses a screenshot that contains a known secret value, before storage. This
  does not detect text rendered in image pixels.
- Scrubbing happens before the diff-copy check and before hashing. The content address names the scrubbed bytes,
  never the original text.
- Existing `[redacted]` markers stay unchanged.
- Review packets use the same rules. Their markers name what they replaced, for example `<redacted:token>`,
  `<redacted:assignment>`, `<redacted:bearer>`, `<redacted:private-key>` or `<redacted:gateway-key>`. Markers of both
  forms stay unchanged.
- Each review packet manifest has `gatewayKeyScrubbed`. It is `true` when the rendered packet holds a
  `<redacted:gateway-key>` marker. Then a rebuild of `packetHash` needs the same `AI_GATEWAY_API_KEY` or
  `ADLC_JUDGE_API_KEY` value.
- Scrubbing is repeatable. The same text and known values produce the same scrubbed bytes. Scrubbing those bytes again
  with the same known values leaves them unchanged.

#### Limits of clean readers, publication and scrub

- Global and system config and the environment are the owner's. This is not a sandbox.
- Clone-local program keys refuse even when the owner set them. Git keeps no record of who set a key.
- Remote helpers outside `file:git:http:https:ssh` refuse.
- A flagged filtered path refuses, including Git LFS. Stale stat information can report a filtered file as changed
  until the owner's git refreshes the index.
- The owner's `autocrlf` permits LF-to-CRLF-only flagged differences, even under `-text`. Readers do not load clone
  attributes for this comparison. A committed blob that already has a CR gets no such exception, as in git.
- Unix filesystems without an execute bit make a flagged `100644` path refuse.
- The core does not catch config that changed between the scan and the command.
- Submodules deeper than eight levels refuse.
- Review snapshots (`adlc-review`) and change packs (`adlc-packs`) still use git from PATH and clone config.
- Discovery in `adlc-core/src/git.rs` follows `core.worktree` with git from PATH. The clean check refuses redirects
  itself. But a run started at the top of a submodule checkout trusts that submodule's `core.worktree`.
- Not built yet: trusted git for review snapshots, change packs and discovery.
- Windows git has no stat-cache change time. An edit that keeps the size and restores mtime is not seen. There is no
  execute bit or link type to check, so `core.fileMode` and `core.symlinks` stay as the clone sets them.
- Some Unix git builds compare change time only to whole seconds. A same-size edit with restored mtime within that
  second can also escape the stat cache.
- Absent skip-worktree entries pass when the clone enables `core.sparseCheckout`, which the clone controls. The
  committed tree still holds the file.
- Publication PATH keeps only trusted-permission folders (§7.3, trusted programs). Bare-name credential helpers in
  folders that another group can write are not found, for example a `/usr/local/bin` writable by `staff`. Configure
  them by absolute path.
- Scrub does not recognise call-wrapped values such as `Some("…")`, or types containing quotes.
- Scrub misses unspaced typed assignments such as `password:string=value`. Telling a type from a padded value needs
  language knowledge.

### 9.5 Protection

A signature shows that a statement was not altered. It cannot show that a statement is missing. So the gate copies
every statement it has verified to a place only CI can write. The gate fails when a statement it saw before is gone.

Anyone who can push to origin can move or delete `refs/adlc/*`. A host's branch rules cannot protect that namespace. The
branch mirror (§9.1) can be protected, within limits:

- A chain only grows, so the core only fast-forwards the mirror.
- A ruleset on `adlc/cert/**`, `adlc/evidence/**` and `adlc/reviewed/**` that blocks deletion and force push stops
  anyone from rewinding or removing a mirror after it is published. This includes an agent that can push to origin.
- The ruleset leaves out `adlc/probe/**`, so the probe can delete its ref. It must let the run's pusher create and
  fast-forward the protected branches.
- The ruleset protects only runs that published to the mirror. The gate does not know which name a run used. An
  agent that can push can still delete a canonical `refs/adlc/cert/<ticket id>` and create a mirror with another
  signed chain. The other chain must still pass every check of §10.
- Adding a canonical ref next to a protected mirror only makes the gate refuse with `publication-split`.

Not built yet: this protection. The gate status comment reports it as not checked.

`verify --chain` covers one case without it. A chain whose tip is not a closing statement is `incomplete` (§7.3).

## 10. The pull request gate

`adlc-next verify` runs in CI from the trusted base branch. It never runs code from the pull request. It does these
steps:

1. Computes the signals from the diff.
2. Finds the ticket in the pull request's files, or finds none. A stacked pull request has its own rule (see "Stacked
   pull requests" below).
3. Fetches the certificate ref and verifies every signature against the allowed signers. It reads only two
   fixed names from origin's own repository, built from the ticket id:
   - It lists `refs/adlc/cert/<ticket id>` and its branch mirror `refs/heads/adlc/cert/<ticket id>` (§9.1) in one
     read.
   - When only one exists, it reads that one. When both name the same commit, it reads it.
   - When both exist and name different commits, it fails closed with `publication-split`. It reads neither chain.
     The `publication.*` vectors pin this choice.
   - When the ref moves between the listing and the fetch, it fails closed.
   - The evidence ref `refs/adlc/evidence/<shard>/<ticket id>` follows the same rules.
4. Checks the chain:
   - It has a passing statement for every step the signals require, or a valid waiver of a `not-run` step (see
     "Waived steps" below).
   - Its subject matches the pull request's change. One exception is in "Tests added during mutation" below.
   - Frozen tests were not edited after `test-first` or `base-proof` (see "Frozen files" below).
   - Each passing `test-first` after the first one carries valid `refreeze` evidence (see below).
   - Each `flaky-test` evidence entry matches its passing `build` or `static-checks` statement (see "Flaky passes"
     below).
   - The latest plan approval binds the Appendix checks in the head `spec.md` (see "Approved checks" below).
   - The latest plan approval records each `trust-root-change`, `sensitive-code` and `gate-policy-change` signal of
     the chain (see "Signals after approval" below).
   - No statement seen before is missing. Not built yet: this check (§9.5). The gate reports it as `not-checked`.
5. Reports.

A dependency-only pull request by a listed bot account skips steps 2 to 4 (see "Bot accounts" below).

| Repository mode | A required step is missing |
|---|---|
| `off` | Nothing |
| `warn` (default) | One comment |
| `enforce` | The check fails |

- The gate requires no `pull-request` statement. The ticket's planned steps omit this personal workflow tail. The
  certificate stays the last statement.
- The gate accepts `feedback-round` statements (§9.2). For each step, it checks the latest statement, so a feedback
  round's statements replace the earlier ones of the same step.
- So the gate judges only the last certificate. An earlier certificate never covers the head of a later round: until
  the round's own certificate exists, the check fails.
- Not built yet: the gate accepts statements written by any tool version that the release channel has published.

#### Output

- One status comment, edited in place.
- Not built yet: an inline thread for each rule finding still present on a line the pull request adds. The gate will
  resolve the thread when the finding is gone.
- Not built yet: inline comments where a person must decide.

#### Team rule changes

When the team rule text differs between the base and head of the pull request, the gate needs a passing `review` or
`second-opinion` statement whose `review-eval` evidence passed (§11.2, "Review eval in a run").

- The evidence must be exactly one `adlc.review-eval/1` report in the evidence ref. Its `head` is the statement's tree,
  and its `outcome` is `pass` or `warn`.
- Without one, the gate reports a `review-eval-missing` finding. Under `warn` it is a warning in the comment; under
  `enforce` the check fails.
- When the chain has no passing `review` or `second-opinion` statement at all, the gate reports that too.

#### Flaky passes

A flaky pass at `build` (§6) does not fail the gate. The status comment names each one in its own line: the step, the
failed test files, the test command and the rerun command. The line says that it spent no try.

The gate reads the `flaky-test` evidence of each passing `build` and `static-checks` statement. Each entry must be
present in the evidence ref, match its digest, have a valid shape, and name the statement's step and tree. Otherwise
the gate reports a finding. The checks are `gate_comment_names_a_flaky_pass_at_build` and
`flaky_evidence_must_match_its_statement` in [`gate.rs`](../crates/adlc-gate/tests/gate.rs).

#### Eval chains

Both `verify --chain` and the gate refuse an eval chain in `warn` and `enforce` modes. They exit 1 and name
`--allow-eval` as a harness-only action.

- Full-gate `off` performs no check.
- `verify --chain --mode off` is a usage error (exit 2).
- `--allow-eval` is a valueless CLI flag.
- Full-gate use also requires `gate.allowEval: true` in the trusted base config or its trusted-base policy. Its
  default is false. A pull request's config cannot enable it.
- Do not set `gate.allowEval` in a production repository's gate policy.

Successful eval checking:

- The verdict is `Eval` (exit 0), never `Pass` or `certified`.
- The gate posts no status comment for eval evidence.
- Each statement and the signature summary say `eval`.
- Structural links, required steps and approved-plan coverage still have to hold.

`verify --chain --allow-eval`:

- requires `ADLC_NEXT_EVAL` to name the original config.
- always requires a covered eval plan approval, even for a minimal chain.
- verifies the configured key (§7.5).
- names the cause when the approval check fails. The chain has no plan approval, the approval covers other text, or
  the eval policy is not `approve`.

The core refuses to start a minimal eval run (§7.5). The flag changes nothing for real `--chain` checks. See the
[verify tests](../crates/adlc-core/tests/verify.rs) and [gate tests](../crates/adlc-gate/tests/gate.rs).

#### Express approvals

`gate.allowExpress` is a boolean, false by default. The gate reads it like `gate.allowEval`, from the trusted base
config or its trusted-base policy. A pull request's config cannot enable it.

Without it, an express plan approval gives this finding, and the chain is not certified:

```text
Plan approval by the express lane is not accepted here (gate.allowExpress); a person must approve the plan in a new run.
```

With it, the approval counts as an owner approval. The status comment says:

```text
Plan approved by the express lane; no person approved the plan.
```

A chain with an owner approval gets neither message.

An express approval never covers `gate-policy-change` (§12). When the gate's signals hold it, an allowed express
approval gives this finding, and the chain is not certified:

```text
The express lane approved a plan that changes adlc-next configuration or policy (gate-policy-change); a person must approve the plan in a new run.
```

The gate computes `gate-policy-change` from the `humanGates` section and `policy` of the trusted base config. It does
not read the floor from the organisation policy's own `humanGates`, as a run does not either.

#### Bot accounts

`gate.botAccounts` is a list of host logins, empty by default. Each entry is letters, digits and hyphens, with an
optional `[bot]` suffix. The gate reads it like `gate.allowEval`, from the trusted base config or its trusted-base
policy. The policy's list replaces the config's list. A pull request's config cannot set it.

A pull request passes without a run when all of these hold:

- Every changed file changes only dependency versions: a lockfile, or version strings in a dependency manifest. A
  renamed file or a run data file does not qualify.
- The signals that the gate computes from the diff are exactly `dependency-change`. Any other signal, such as
  `trust-root-change`, `gate-policy-change` or an uncertain `behavior-change`, keeps the normal rules.
- The host API names a listed login as the pull request's author. Letter case does not matter. The gate never reads
  the author from commit names or emails.
- The host API reports the head that the gate checks. Its commit list equals the commits of `merge-base(base,
  head)..head`.
- For each commit, the host API links the author to the same login, and the committer to that login or to the
  host's own account (`web-flow` on GitHub). The host verified the commit signature. So a commit that a person adds
  keeps the normal rules.

The verdict is `Pass`. The status comment says:

```text
Dependency update by the bot account `<login>` (gate.botAccounts): the diff raises only `dependency-change`, so the gate required no run.
```

When the list is set and the diff changes only dependency versions, but another check fails, the gate applies the
normal rules. The status comment then says why:

```text
The bot account rule (gate.botAccounts) did not apply: <reason>. The normal rules apply.
```

The gate reads the host facts through [`Comments::pull_request`](../crates/adlc-gate/src/comment.rs). A host that
cannot report them keeps the normal rules. The rule is in [`bots.rs`](../crates/adlc-gate/src/bots.rs). The
[bot account tests](../crates/adlc-gate/tests/bot_accounts.rs) cover a listed bot, an unlisted author, a bot diff with
another signal, a trust-root path, a commit by a person and a list in the pull request's config.

#### Human gate decisions

The gate checks each decision of the human gate policy (§12) against the effective table of the trusted base: its
`.adlc/config.json` and the policy file that it names. The paths of the pull request's diff apply the `paths` caps.

- A plan approval with `Adlc-Actor: policy` counts as an owner approval only when every plan-approval gate of the
  gate's signals has the value `policy`, or the value `grant` and the run's valid grant names it ("Run grants at
  the gate" below). `gate-policy-change` maps to `policyChange`, which is always `person`.
- The approval must name the approver `rules` or `model` (`Adlc-Approver`). A `model` approval also needs a
  plan-approval gate that the run's valid grant opens.
- The closing statement must carry a `gate-record` when the policy approved the plan, or when a ticket decision is
  `by: policy`. The record must list the approval and each such decision.
- Each decision in the record must have the approver `rules` or `model`, and a gate whose value is `policy`. A
  decision of a `grant` gate must name the run's valid grant, and the grant must name the gate.
- The approver `model` counts only for a `grant` gate that the run's valid grant opens. It never counts for a gate
  that the rules settle alone.
- A decision on `waiver`, `waiverNotBuilt`, `reviewDecision` or `refreeze` needs the approver `model`, the run's valid
  grant, a grant that opens the gate and an answer that the gate covers (§7.2, "Decisions after the plan"). The gate's
  signals must not hold `gate-policy-change` or `ownership-change`, and the diff must not touch the fixed floor of
  §7.2, "Decisions after the plan". The signals may hold `trust-root-change` only when the run's valid grant also
  opens `trustRoot`.

A violation fails the check in `warn` and in `enforce`. The finding names the human gate and ends with "a person must
decide in a new run", or "a person must approve the plan in a new run" for an approval. When a `paths` entry caps the
gate, the finding also names the cap and the first changed path under it. For example:

```text
The human gate policy approved the plan, but the base policy needs a person for `planApproval.sensitive-code`; a person must approve the plan in a new run.
```

With a valid `gate-record`, the chain stays `certified`. The status comment shows the counts, then one line for each
policy decision:

```text
Human gates: 1 decided by a person, 2 by the policy.
Decided by the human gate policy (`rules`): `planApproval.unclear-request` for `approval-0123456789ab`: `approve`
```

With a grant decision, the counts end with `, <n> under grant <id>`, and the decision's line names its approver and
the grant: ``Decided by the human gate policy (`model`, grant `<id>`): …``. A decision with a `reason` adds
``. Reason: `<reason>` `` to its line. When the policy decided after the plan in a change with
`trust-root-change`, the comment adds: "This change touches a trust root. The base's `trustRoot` human gate and the
run's grant let the policy decide after the plan."

#### Run grants at the gate

The gate checks the `run-grant` of the closing statement (§9.2) against the trusted base. The grant holds only when
all of these hold:

- Its id is the id of its grant file, and the grant file is valid (§12, "Run grants").
- A launch grant's signature verifies with a key in the trusted base's `humanGates.grantKeys`, for the namespace
  `adlc-next-grant`.
- A terminal grant's commit holds the grant file as its only file, has no parent and carries exactly one
  `Adlc-Actor: person`. The host verifies the commit's signature, and its committer email is in the allowed domain, as
  for a person's approval (§9.3). In unsigned mode, the gate checks no signature.
- Its `repository` is the pull request's repository (`--repo` or `GITHUB_REPOSITORY`).
- Its `request`, when present, is the digest of the ticket's request text.
- It expires after the time of the closing statement.

A `run-grant` that does not hold is a violation. It fails the check in `warn` and in `enforce`. The finding names the
grant and the reason, and ends with "A person must decide in a new run." A decision that names a grant that does
not hold, or a grant that does not name its gate, is also a violation. The base's `max`, the organisation's `max` and
the `paths` caps apply before the grant, so a grant never opens a gate that the base keeps at `person`. A standing
grant's `personalLevel` raises a gate to `grant` at most, within the same caps.

The [gate tests](../crates/adlc-gate/tests/gate.rs) cover these rules.

#### Remote approvals

A plan approval with `Adlc-Approval-Source: remote` counts as an owner approval only when its remote decision holds
against the trusted base. The gate checks each such approval:

- Its evidence is exactly `approved-plan`, `approved-checks`, `approval-schema` and `remote-decision`. An approval that has one of the
  source and the `remote-decision` entry without the other does not hold.
- The record in the run's evidence ref has the digest of its entry, the schema `adlc.remote-record/1`, and the id of
  its decision file.
- The decision's signature verifies with a key in the trusted base's `humanGates.grantKeys`, for the namespace
  `adlc-next-remote`.
- The decision is an `approve` for the pull request's repository (`--repo` or `GITHUB_REPOSITORY`) and for this run.
- Its `plan` and `checks` are the statement's `approved-plan` and `approved-checks`, and its `question` is the approval
  question of that plan.
- The statement's `time` is from `issued` until before `expires`.
- No earlier plan approval of the chain used the same decision id.

When the trusted base sets `humanGates.remoteApproval` to `required` (§12), every plan approval with
`Adlc-Actor: person` must be a remote approval that holds. A terminal or chat approval is then a violation too. Use it
when agents run on machines that hold a signer that the host accepts as a person.

An approval that does not hold is a violation. It fails the check in `warn` and in `enforce`. The finding names the
statement and the reason, and ends with "A person must approve the plan in a new run." The statement commit's own
signature is judged as for any statement (§9.3). The
[gate tests](../crates/adlc-gate/tests/gate.rs) `a_remote_approval_signed_by_a_listed_key_certifies_contract` and
`a_forged_replayed_or_misbound_remote_approval_fails_contract`,
`a_remote_approval_outside_its_time_window_fails_contract` and
`a_base_that_requires_remote_approvals_refuses_other_person_approvals_contract` cover these rules.

#### Prompt approvals

A plan approval with `Adlc-Approval-Source: prompt` holds only when the trusted base allows prompt approvals: its
effective `humanGates.promptApproval` is `allowed` (§12). Otherwise it is a violation, in `warn` and in `enforce`. The
finding names the statement and `humanGates.promptApproval`.

- A prompt approval is not a remote approval. When the trusted base sets `humanGates.remoteApproval` to `required`, a
  prompt approval is a violation too, and the core offers no approval prompt.
- A person plan approval whose `Adlc-Approval-Source` cannot be read, such as a repeated trailer, is a violation.
- **The signer.** The signature judgement (§9.3) applies to a prompt approval as to any person approval: its
  committer email must match `signing.emailDomain`. In a cloud container, the run's signer is often the container's
  own identity outside that domain, so a prompt approval, like the run's other statements there, is evidence-only.
  The gate cannot tell a prompt approval that the core wrote from a commit with the same trailers that something else
  in the container signed, because the binding of §8 lives only in the run's state folder. So no setting trusts the
  container's signer for prompt approvals.
- The source is a record of how the core signed, not a proof of a person. A process in the agent's container that the
  guard does not see, such as one left running from an earlier step, can run the hooks with a forged input and get a
  `prompt` approval (§8, "Plan approval through the prompt"). Under Claude Code, the agent has no other way to sign a
  plan approval, so the opt-in gives that process a route. Allow prompt approvals only where that risk is acceptable.
- The [gate test](../crates/adlc-gate/tests/gate.rs)
  `a_prompt_approval_holds_only_where_the_trusted_base_allows_it_contract` covers these rules.

#### Remote reopens

A `feedback-round` statement (§6) with `Adlc-Approval-Source: remote` counts only when its remote decision holds
against the trusted base. The gate checks each such round:

- Its round record (`feedback-round` evidence) holds the decision as `remote`: the schema `adlc.remote-record/1`, the
  id, the decision file and its signature. A round that has one of the source and the `remote` record without the
  other does not hold.
- The record's id is the id of its decision file.
- The decision's signature verifies with a key in the trusted base's `humanGates.grantKeys`, for the namespace
  `adlc-next-remote`.
- The decision is a `reopen` for the pull request's repository and for this run.
- Its `commit` is the subject of the certificate right before the round, and its `question` is the reopen question of
  that commit.
- Its `round` is the round's number in the chain, and the round record's `round` is the same number.
- Its `items` are exactly the ids of the round record's items.
- The statement's `time` is from `issued` until before `expires`.
- No earlier round of the chain used the same decision id.

A round that does not hold is a violation. It fails the check in `warn` and in `enforce`. The finding names the
statement and the reason, and ends with "The owner must reopen the run again." A round from the terminal or from a
chat page has no `remote` record, and the gate judges its signature as for any person statement (§9.3). The
[gate tests](../crates/adlc-gate/tests/gate.rs) `a_remote_reopen_signed_by_a_listed_key_certifies_contract` and
`a_forged_replayed_or_misbound_remote_reopen_fails_contract`, and the end-to-end check
`remote_reopen_binds_to_the_certificate_and_items_and_acts_once` in
[`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs), cover these rules.

#### Waived steps

A required step whose latest statement is `not-run` counts only with a valid waiver. A waiver is valid when all of these
hold:

- It binds the stored bytes of that latest `not-run` statement.
- Its signature outcome is `certified` and its actor is `person`. In an eval chain that the gate accepts, its outcome is
  `eval`.
- A policy waiver has the outcome `certified`, `Adlc-Approver: model` and a `gate-record` decision `continue` to
  `not-run-<step>`. That decision names the step's waiver gate and passes the checks of "Human gate decisions" above.
  A policy waiver that fails this is a violation.
- The waiver and the waived statement name a commit in the pull request's history. The base counts, as for plan
  approval.

Any doubt leaves the step unwaived. Without a valid waiver, the step is a finding: `enforce` fails it and `warn` reports
it. The finding names `adlc-next approve --waive <step>`. A waived step adds a line to the status comment:

```text
Step `review` did not run; a person waived it. Reason: `…`
```

For a policy waiver, the line names ``the human gate policy (model, grant `<id>`)`` in place of `a person`. A re-freeze
whose `refreeze` evidence has a `policy` record names ``the human gate policy's confirmation (model, grant `<id>`)``
in place of ``the owner's confirmation``.

A later statement of the same step replaces the waived one. So a waiver never hides a later `fail`. The
[gate tests](../crates/adlc-gate/tests/gate.rs) cover each case.

#### Approved checks

Plan approval freezes the Appendix checks (§4). The gate reads the latest passing `plan-approval` statement and its
`approved-checks` digest (§9.3).

| Approval | Result |
|---|---|
| `approved-checks` equals the digest of the head `spec.md` checks | Pass |
| `approved-checks` differs | A finding. The checks changed, were added or were removed since approval. |
| No `approved-checks`, statement `time` before `2026-12-02T00:00:00Z` | Pass, with a note |
| No `approved-checks`, any other `time` | A finding |

- The cutoff is `APPROVED_CHECKS_SINCE` in [`checks.rs`](../crates/adlc-gate/src/checks.rs). The tool writes
  `approved-checks` in every approval from that time on.
- The cutoff is a time because nothing else tells an older approval from a new one. No statement field marks the
  change, and the tool version is the same on both sides of it. The statement `time` is signed with the approval.
- Known gap: an approval made by an older tool before the cutoff has no entry and counts as older.
- A `time` that is not `YYYY-MM-DDTHH:MM:SSZ` is never before the cutoff.
- The same rules apply to the plan approval that a config-only exception reads (§6).

#### Approval schema

The gate compares the `approved-plan` digest with the plan at head: the spec at head and the ticket at head (§4).

| `approval-schema` | `approved-plan` | Result |
|---|---|---|
| None, or `adlc.approval/3` | Equals the schema 3 digest | The approval covers the plan |
| None, or `adlc.approval/2` | Equals the schema 2 digest, statement `time` before `2026-12-08T00:00:00Z` | The approval covers the plan |
| `adlc.approval/N`, N above 3 | Any | A finding: the schema is newer than this gate |
| Any | Any other digest or time | A finding: the approval does not cover the plan |

The finding for a newer schema names the schema and the gate as the thing to update:

```text
Approval schema adlc.approval/4 is newer than this gate; update adlc-next on the gate.
```

- The cutoff is `APPROVAL_V3_SINCE` in [`checks.rs`](../crates/adlc-gate/src/checks.rs). Approvals from that time on
  must cover the ticket's `tests` field.
- A `time` that is not `YYYY-MM-DDTHH:MM:SSZ` is never before the cutoff.
- The same rules apply to the plan approval that a config-only exception reads (§6).
- N is a decimal number without leading zeros. Any other schema name gives the finding that the approval does not
  cover the plan.
- The rules are [`plan_verdict`](../crates/adlc-ticket/src/approval.rs).
  [The approval evidence vectors](../conformance/vectors/signing/approval-evidence.jsonl) pin the old and the new
  evidence shapes. The check is `approval_evidence_vectors_contract` in
  [`approval.rs`](../crates/adlc-ticket/tests/approval.rs).
- The conformance checks are `a_schema_2_plan_digest_passes_only_before_the_cutoff_contract`,
  `a_tests_change_after_approval_fails_the_gate_contract`,
  `approval_evidence_that_names_its_schema_passes_contract`,
  `a_digest_of_another_schema_than_the_named_one_fails_contract` and
  `a_newer_approval_schema_names_the_gate_update_contract` in [`gate.rs`](../crates/adlc-gate/tests/gate.rs).

The finding for changed checks is:

```text
The Appendix checks in spec.md differ from the checks the owner approved; restore the approved checks, or ask the owner to approve the updated plan.
```

The note for an older approval is:

```text
Plan approved before approvals recorded the Appendix checks; the gate did not compare them with the approved checks.
```

The pinning tests are `approved_checks_that_match_the_head_spec_pass_contract`,
`a_check_changed_after_approval_fails_the_gate_contract`, `a_new_approval_without_approved_checks_fails_contract`,
`an_older_approval_without_approved_checks_passes_with_a_note_contract` and
`approval_evidence_of_another_shape_fails_contract` in [`gate.rs`](../crates/adlc-gate/tests/gate.rs).

#### Signals after approval

The gate reads the signals of the chain: the signals it computes from the diff, the ticket's signals and every
statement's signals. The latest passing `plan-approval` statement must record each `trust-root-change`,
`sensitive-code` and `gate-policy-change` signal among them in its `signals` field (§9.3).

- For each such signal that the approval does not record, the gate gives one finding. The chain is not certified.
- The approval's time does not matter. An older approval records no such signal, so a chain with one of these signals
  and an older approval fails. The owner approves the plan again in a run of the current tool.
- A chain without these signals is not affected.
- Other signals that add `plan-approval` do not need to be recorded. The approved plan text covers them.

The finding is:

```text
The latest plan approval does not record the <signal> signal; ask the owner to approve the plan again in the run, so that the approval covers it.
```

The rule is in [`not_approved`](../crates/adlc-signals/src/steps.rs). The vectors in
`conformance/vectors/signals/approval.jsonl` pin it. The pinning tests are
`a_trust_root_change_after_approval_fails_the_gate_contract`,
`an_approval_that_records_the_trust_root_change_passes_contract`,
`a_sensitive_change_after_approval_fails_the_gate_contract`,
`an_older_approval_does_not_cover_a_trust_root_change_contract` and
`an_older_approval_still_passes_without_a_gated_signal_contract` in [`gate.rs`](../crates/adlc-gate/tests/gate.rs), and
`late_signal_reopens_approval_without_dirtying_the_ticket_and_run_passes_verify` in
[`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs).

#### Frozen files

The frozen files are the files that the latest passing `test-first` or `base-proof` froze (§6). The gate checks every
commit after the subject commit `F` of that statement, up to the head. These commits do not count: commits that `F`
contains, and commits that the base contains.

- A commit on the ancestry path from `F` to the head fails when a frozen file in it differs from `F`. So an edit that
  a later commit restores still fails.
- A commit on a side branch fails when a frozen file in it differs from `F` and from each of its parents. Such a branch
  can fork before `F` and merge later. So an edit on that branch fails even when the branch restores the file before
  the merge.
- A side-branch commit that does not touch a frozen file passes. A side-branch commit that writes the frozen content
  passes too.
- A frozen file that becomes a directory counts as a change to that file.

One exception covers a test that grew at mutation (§6 "Mutation: tests in run-owned files"). The gate accepts a change
to a frozen file of the latest passing `test-first` only when all of these are true:

- The `test-first` commit adds the file: it does not exist at the merge-base. A built-in pack names it as a test, and
  it is not run metadata under `.adlc/`.
- The latest `mutation` statement passes. Its tree holds the same entry for the file as the head: the same mode and
  blob.
- The head entry is a regular file with the mode that the file has at `F`.
- Every commit after `F` that touches the file, on any branch that the base does not contain, holds a regular file
  with the mode at `F`. Its bytes equal the bytes at `F`, or only add lines to them. The [growth
  vectors](../conformance/vectors/gate/test-growth.jsonl) pin the line rule.

Any read problem counts as a change. A test that exists at the merge-base never qualifies. The pinning tests are
`run_owned_test_grown_at_mutation_passes_verify`, `run_owned_test_with_a_changed_frozen_line_still_fails_verify`,
`run_owned_test_grown_without_a_passing_mutation_still_fails_verify` and
`base_test_grown_at_mutation_still_fails_verify` in [`gate.rs`](../crates/adlc-gate/tests/gate.rs).

The pinning tests are `restored_frozen_test_still_fails`,
`frozen_test_edit_on_side_branch_restored_before_merge_fails`, `side_branch_before_test_first_without_frozen_edits_passes`
and `side_branch_that_writes_the_frozen_content_passes` in [`gate.rs`](../crates/adlc-gate/tests/gate.rs).

#### Re-frozen tests

The gate checks the frozen files of the latest passing `test-first` only. So each passing `test-first` after the first
one must carry `refreeze` evidence (§9.2) that matches the history. The gate reads the bytes from the run's evidence
ref and checks them against the statement digest. It then checks, against the statement before:

- The record has the right shape: the schema, a reason, sorted files, and two different commits.
- `previous` and `head` name the subject commits of the two statements, and both are in the pull request's history.
- `files` are exactly the tests frozen at `previous` that differ at `head`. The gate derives those tests as it does for
  any freeze. A frozen test missing at `head` is a finding.
- `digest` is their change digest.
- The config and the ticket are the same at both commits.
- A `policy` record needs each file at the merge base of the change, and its `diff` must equal the gate's own cut diff
  of `files` from `previous` to `head`. The gate-record must also hold a `refreeze-accept` decision under the same
  grant that passes "Human gate decisions" above.
- A failed check of evidence that holds a `policy` key, a missing decision, and a `refreeze-accept` decision without
  any re-freeze evidence that names the policy are violations. They fail in `warn` too.
- [`refreeze_cut_diff`](../crates/adlc-evidence/src/refreeze.rs) fixes every option that shapes the diff text, so the
  repository's own git config and attributes do not change it.

Any failed check is one finding. It names the problem and asks to restart the run, or to freeze the tests again with
the owner's confirmation at build.

For each valid re-freeze, the status comment says:

```text
Frozen tests changed at build with the owner's confirmation. Reason: `<reason>`
```

The reason is scrubbed and cut at 200 characters. The pinning tests are `only_latest_test_first_freezes_files`,
`a_later_test_first_without_refreeze_evidence_fails`, `refreeze_evidence_must_match_the_change` and
`refreeze_evidence_cannot_cover_a_config_change` in [`gate.rs`](../crates/adlc-gate/tests/gate.rs).

The evidence is local run data, like other statement evidence. It shows that the core recorded the owner's
confirmation, not that a person signed it.

#### Tests added during mutation

Mutation can add tests after `build` and `static-checks` pass (§6): in new test files, or as added lines in a test that
the run created at `test-first`. "Frozen files" above checks the added lines. Then the latest `build` and
`static-checks` statements name an older tree, and their patch ids differ from the pull request's change.

The gate accepts such a `build` or `static-checks` statement only when all of these are true:

- The statement passes.
- The latest `mutation` statement passes, comes after it in the chain, and has the pull request's patch id.
- The latest `static-checks` statement passes and comes before that `mutation` statement.
- The `mutation` evidence names the tree of that `static-checks` statement as `staticCheckBase`. The gate reads the
  evidence bytes from the run's evidence ref and checks them against the statement digest.
- Between the statement's tree and the `mutation` tree, each change other than run data (§9.2) adds or edits a
  regular file that a built-in pack names as a test. A deleted, renamed or non-test file does not qualify.
- No gitlink or `.adlc` symlink disables the run data exclusion in the `mutation` tree.

In every other case, a different patch id stays a finding. The rule never applies to other steps. The pinning tests
are in [`gate.rs`](../crates/adlc-gate/tests/gate.rs) and
[`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs):

- `test_added_after_build_passes_when_mutation_checked_final_tree`
- `non_test_file_after_build_still_fails_verify`
- `deleted_test_after_build_still_fails_verify`
- `test_after_build_fails_verify_without_mutation_proof`
- `test_after_build_fails_verify_when_build_follows_mutation`
- `mutation_added_clean_test_finishes_without_rebuilding`
- `test_added_after_mutation_still_fails_verify_for_stale_patch_ids`

#### Existing work

A pull request written outside the tool starts a run for existing work with `/adlc-next` on its branch. That run gets a
plan, owner approval, base proof and the normal checks its signals require. It does not get only the steps missing
from an earlier process.

The gate re-derives the merge-base, diff, signals and patch id from its trusted view. Either of these requires
`base-proof`, an owner plan approval and `review` with `spec-diff`:

- a ticket `existingWork` object.
- `existing-work` in the ticket or in any statement.

Any `test-first` statement in that chain is a finding.

The gate trusts the signed proof result. It does not execute the tests. It checks:

- the recorded base and head against history and patch id.
- the approval digest.
- the frozen tests, config and ticket.
- for a config-only exception, the person's approval, the committed change paths and the signed proof evidence (§6).

Rebase rules:

- A clean rebase can match by patch id. The patch id is whitespace-exact, also when the original objects are pruned.
- The rebased proof boundary must hold the sealed ticket, not just an earlier code commit with the same patch id.
- With pruned original objects, the approved patch id and the current ticket supply that binding.

`Known gaps` rules, at plan-approval verification:

- A `Known gaps` section without `existing-work` is a finding.
- A ticket with `existingWork.intent.source: "request"` requires a nonblank section. `None.` is valid.
- Other existing-work chains may omit it, for compatibility with older runs.
- Planning requires it for every new existing-work run (§4).

Only a successful check includes the existing-work summary, in text and in JSON `existingWork`.

- The gate derives the commit list and count from history, not from the ticket's display list.
- It shows up to 20 commits, then `+N more`.
- It scrubs and escapes subjects and logins.

The status comment includes:

```text
Existing work: <N> commits on base <12-character base>, up to <12-character head>.
- <7-character sha> `<subject>`
Owner: approved on GitHub by `<login>` at <recorded head>, pull request #<N> (recorded by the run, not checked).
Intent: from the pull request description.
Tests were not written first. The core proved them against the base (base-proof).
```

- For `runner`, the owner line is `Owner: the person who ran it (<reason>).`
- The intent line can instead name the commit messages or the owner's answer. With source `request`, the line is
  `Intent: from the request.`
- For `config-only-no-test`, the tests line says the owner approved no new test and no base test proof was made.
- For other proofs, the tests line is fixed, even for a `no-tests-required` proof. That evidence makes no test claim.

[Gate scenarios](../crates/adlc-gate/tests/existing_work.rs) pin the derived report and rebase checks.
#### Stacked pull requests

A stacked pull request carries the commits of its parent run. After the parent is squash-merged and the child pull
request is retargeted to the base, the diff holds two or more changed `ticket.json` files. The gate then chooses one run.

- A changed ticket is merged when the same ticket path exists on the base commit. The gate reads a merged ticket's
  `links.stack.parent` from the base, and the child's from the head.
- Exactly one changed ticket must not be merged. That ticket is the child.
- The child's `links.stack.parent` must name a merged ticket. The gate follows each parent link through the changed
  tickets. The chain must reach every merged ticket on the branch, with no loop.
- The gate then judges the child run only. It reads the child's ticket and certificate chain, and not the parent's.
- The gate judges the same diff as for any pull request: `merge-base(base, head)..head`. That diff still holds the
  parent's changes. The child run's base is the same merge base, so the child's statements certify that diff. The
  signals, the patch id and the diff checks use it.

The status comment adds one line before the findings:

```text
Stacked pull request: judged run `<child>` only. Its merged parent runs: `<parent>`.
```

The gate fails closed. Each case is a finding with a next action:

| Case | Next action |
|---|---|
| Two or more changed tickets are not merged | Keep one run's ticket; merge the parent first, or rebase without the parent's commits |
| Every changed ticket is merged | Rebase without the parent's commits |
| The child has no `links.stack.parent` | Rebase without the parent's commits |
| The parent link does not reach every merged ticket | Rebase without the parent's commits |

The rebase example in the next action is `git rebase --onto main <parent branch>`. With one changed ticket, the gate
judges that run as before and adds no line.

[Stack vectors](../conformance/vectors/gate/stack.jsonl) pin the choice. [Gate scenarios](../crates/adlc-gate/tests/stack.rs)
pin the report.
## 11. Packs

### 11.1 Language pack

A language pack is a folder with these files:

- `pack.json`: the manifest below.
- One or more `*.wasm` files: the tree-sitter grammars that the manifest names.
- `rules.json`: the mutation rules.
- `lint.json`: lint rules, when a static check names them.
- `LICENSE`: the licences of the grammars.

The test repository that the pack must pass is not in the pack folder. It is in `conformance/packs/<id>/test-repo`.

The manifest:

```json
{
  "schema": "adlc.pack/1",
  "id": "typescript",
  "files": ["**/*.ts", "**/*.tsx"],
  "testFiles": ["**/*.test.ts", "**/*.spec.ts", "**/*.test.js", "**/*.spec.js", "**/*.test.mjs", "**/*.spec.mjs", "**/*.test.cjs", "**/*.spec.cjs", "**/__tests__/**"],
  "testFocusSkipMarkers": [".only", ".skip", ".fixme", ".skipIf", ".runIf", "xit", "fit", "xtest", "xdescribe", "fdescribe"],
  "test": { "command": null, "results": null },
  "staticChecks": [
    { "id": "typecheck", "command": "node node_modules/typescript/bin/tsc --noEmit", "scripts": ["typecheck:affected"], "besideTests": true },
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

#### Test files and results

- `test.command` is `null` in the shipped pack. The repository sets it.
- `test.results` names the per-test result format: `junit`, `tap`, `libtest-json` or `null`. The core reads all
  three formats.
- `testFiles` also names JavaScript tests, so they count for `test-first`. The pack's `files` stay TypeScript. A
  JavaScript-only project therefore runs no TypeScript checks at `static-checks`.
- `testFocusSkipMarkers` is an optional list of nonempty literal strings. It is empty by default. The core checks
  text appended to existing test files for these markers.
- When a marker starts or ends with a letter, number, `_` or `$`, the text character next to that edge cannot be
  one of these. So `.skip` does not match `.skipped`, and `xit` does not match `exit`.
- The match ignores whitespace before and after `.`. So `it . only(` and `it. only(` match `.only`.
- A quoted string in brackets counts as `.` and the name. So `it['only'](` matches `.only`.
- A marker `.name` also matches `name` as a key inside `{…}`, with or without quotes. So the destructured alias in
  `const {only} = it` matches `.only`.
- The guard and `done` use this same match. Other spellings stay out of scope, such as `#[cfg_attr(test, ignore)]`.

#### Per-test results at `build`

A **frozen test** is a test file that `test-first` or `base-proof` froze. Exit codes alone cannot show that a frozen
test ran, because a filter or a skip can leave it out. So, at `build`, the core reads per-test results.

- A frozen test needs results when a pack whose `testFiles` match it names a `test.results` format. A deleted frozen
  test needs none.
- When a frozen test needs results, the core creates a fresh folder in the system temporary folder, outside the
  working tree. It removes the folder after `build`.
- The core sets `ADLC_NEXT_TEST_RESULTS` for each test command to `<id>.results` in that folder. The command writes its
  results to that file. The core refuses when the file exists before the command runs.
- After the test commands pass, the core reads every results file that exists. It does not follow a symlink, and it
  refuses a results path that is a symlink or not a regular file. A missing file adds no test cases.
- `build` refuses when a needed frozen test has no test case in the results, or when one of its cases was skipped or
  did not pass. A filtered-out test is reported as skipped or not at all, so it refuses too. Empty results refuse
  the same way.
- `build` also refuses a results file that it cannot read, and frozen tests whose packs name different formats.
- When a frozen test needs results, `build` does not reuse the quick test rerun, because that rerun wrote no results.

The core reads these parts of JUnit XML:

| Part | Meaning |
| --- | --- |
| `testcase` | One test case |
| `skipped` child of a `testcase` | The case was skipped |
| `failure` or `error` child of a `testcase` | The case did not pass |
| `file`, `filepath` or `classname` of a `testcase` | The paths of the case, nearest first |
| `file`, `filepath` or `name` of each enclosing `testsuite` | More paths of the case, inner suite first |

A path names a frozen test only when it is exactly that test's path from the repository top, after `\` becomes `/`
and a leading `./` is removed. An absolute path inside the repository counts from the top. A case whose paths name no
frozen test counts for none. The [test results vectors](../conformance/vectors/packs/test-results.jsonl)
pin each format. The reader is in [`test_results.rs`](../crates/adlc-packs/src/test_results.rs).

The shipped Rust and TypeScript packs name no format, so they set `test.results` to `null`:

- Stable `cargo test` writes no per-test results file. Its JSON output needs an unstable flag and does not name the
  source file of a test.
- A TypeScript test command can write JUnit XML, but each repository chooses its runner and reporter. A shipped format
  would refuse every repository whose command does not write that file.

With no format, `build` proves the frozen tests only from the test command's exit code. A filter or a skip in the
command can then leave a frozen test out without a refusal. The `test-first` focus and skip markers still catch
markers that a change adds to an existing test file.

A repository opts in, per pack, with `test.results` in `.adlc/config.json`:

```json
{ "test": { "command": "pnpm test:ci", "results": { "typescript": "junit" } } }
```

- `test.results` is an object. Each key is the id of a shipped pack. Each value is `"junit"`, `"tap"` or
  `"libtest-json"`, the formats the core reads.
- The format replaces the pack's own `test.results` for that pack. A pack that the setting does not name keeps its
  own value.
- The setting is part of `.adlc/config.json`, so the config freeze covers it. The core refuses an unknown pack id,
  another value, or a value that is not an object, and names the key.
- The test command writes results in that format to the file that `ADLC_NEXT_TEST_RESULTS` names. Build fails closed. When the
  file is missing or empty, no case names a frozen test, so `build` refuses.
- Without the setting, the default stays exit codes only.

The core reads TAP (version 13 or 14) like this:

| Part | Meaning |
| --- | --- |
| `ok` point | One test case that passed |
| `not ok` point | One test case that did not pass |
| `# SKIP`, `# SKIPPED` or `# TODO` directive | The case was skipped |
| `file` or `location` key in the YAML block of a point | A path of the case, first. `file://` and a trailing `:line:column` are removed |
| Description of the point | The next path of the case |
| `# Subtest:` name that encloses the point | More paths of the case, inner subtest first |

TAP has no file field, so a path comes from these parts only. `build` refuses TAP with no `TAP version 13` or
`TAP version 14` line, a `Bail out!` line, a level of test points with no plan line, and a plan whose count differs
from the points of its level. A nested point is a case, and so is the point of its parent.

The core reads libtest JSON, one JSON object on each line, like this:

| Part | Meaning |
| --- | --- |
| `test` event `ok` | One test case that passed |
| `test` event `ignored` | The case was skipped |
| Any other `test` event, such as `failed` or `timeout` | The case did not pass |
| `file` or `source_path` of the event | The paths of the case, in this order |

`build` refuses a line that is not JSON, a `test` event outside a suite, a test that starts and does not end, a suite
that does not end, and a suite that ends another count of tests than its `test_count`.

Libtest JSON applies only when the repository can run it:

- Stable `cargo test` accepts `--format json` only with `-Z unstable-options`. That needs a nightly toolchain, or
  `RUSTC_BOOTSTRAP=1`.
- Libtest names the test, not its source file. The test command must add a `file` field to each `test` event, with the
  path of the test file from the repository top. Without it, no case names a frozen test, so `build` refuses.
- The command writes only the JSON lines to the results file. Other output, such as the `running` lines, refuses.

A TypeScript command can use the vitest or jest JUnit reporter with that file as its output. A Rust command can run
`cargo nextest run` and copy its JUnit output to that file. Nextest names the test binary, not the file. So the command
adds a `file` attribute to each `testsuite`, with the path of the test file from the repository top.

#### Inline test modules

`testModules` is optional. It names items inside implementation files that count as tests. The Rust pack sets it:

```json
"testModules": {
  "files": ["**/*.rs"],
  "item": "mod_item",
  "attributeItem": "attribute_item",
  "attribute": "#[cfg(test)]",
  "excludeAttributes": ["#[path"]
}
```

The core finds test modules with the pack's own tree-sitter grammar. It never uses text patterns.

- A rule covers a file that `files` match and that no pack's `testFiles` match. A file that `testFiles` match is a
  whole test file.
- A **test module** is an `item` node with a `body` field. One of the `attributeItem` nodes right before the item must
  equal `attribute` when its whitespace is removed. Comments between these nodes do not count.
- An item is not a test module when one of those attribute nodes, with its whitespace removed, starts with an entry
  of `excludeAttributes`. In Rust, a `#[path]` module is not a test module.
- Only the exact attribute counts. In Rust, `#[cfg_attr(test, …)]`, `#[cfg(any(test, …))]`, `#[cfg(test)]` on an item
  that is not a module, and a module that a macro writes are not test modules.
- The **span** of a test module runs from the first of those attribute nodes to the end of the item.
- A test module inside a test module is part of the outer span. A declaration without a body, such as `mod tests;`,
  has no span.
- A file with a syntax error, or a file that takes more than five seconds to parse, cannot be parsed. It has no spans.

At `test-first`:

- Besides `testFiles`, the edit guard lets `test-first` write each file that a rule covers and that holds a test
  module on disk. A file without a test module stays closed to `test-first`, as before. So a file cannot gain its
  first test module at `test-first`; put that test in a file that `testFiles` match.
- The core compares each changed file that a rule covers at the comparison base and on disk. The comparison base is
  the run base, or the commit that `minimal` recorded ([`test-first` after `minimal`](#test-first-after-minimal)).
  A missing file has no modules and no tokens.
- When the core cannot parse either version, it cannot find the module. It treats the whole file as frozen, so it
  refuses with `code-changed` and names the file and the reason.
- When neither version has a test module, the rule does not apply. The file is not a test, so the run still needs
  another test that fails at HEAD.
- Otherwise the core compares the tokens outside the spans. Whitespace between tokens does not count. Comments,
  including doc comments, and string text are tokens. When the tokens differ, `test-first` refuses with
  `code-changed`. So adding `#[cfg(test)]` to a code module, or removing it from a test module, is a code change.
- When only the spans changed, the file counts as a test file. The format checks, static checks and lint run on it as
  on other changed tests.

Freezing a file with test modules:

- The `frozen.json` entry keeps the whole-file `sha256` and adds `testModules`. This is the SHA-256 of the spans in file
  order. For each span, the hash input is its byte length in decimal, a `:` and then its bytes.
- Later checks compare only `testModules`. So an edit outside the modules stays allowed, and the edit guard does not
  block the file. An edit inside a module refuses with `frozen-changed`.
- When the file on disk cannot be parsed, the check compares the whole file with `sha256`. A refusal then says that the
  core treats the whole file as frozen.
- The gate classifies the files and compares the module digest of each commit after `test-first` with the same
  functions.
- `base-proof` treats only files that `testFiles` match as tests.

The trade-off: the guard closes each file without a test module, but the core does not refuse a change to such a file
at `test-first` when the change reaches it in another way. That change is not a test, and the test command must still
fail at HEAD.

The [test-module vectors](../conformance/vectors/packs/test-modules.jsonl) pin the spans, the digests and the
`test-first` change rule. The pinning tests are `test_first_freezes_only_the_inline_test_module`,
`a_frozen_module_file_that_cannot_be_parsed_is_frozen_whole`,
`test_first_refuses_code_changes_outside_inline_test_modules` and
`test_first_refuses_an_inline_module_file_that_cannot_be_parsed` in
[`steps.rs`](../crates/adlc-packs/tests/steps.rs).

#### Scoped test commands

Repository `test.scopes` lists `{paths, command}` entries beside `test.command`. Each step picks its test commands
from its checked tree:

1. Read the changed files with the packs' changed-file reader. Include deleted and renamed-away paths.
2. Drop the run data that §5 exempts.
3. When `.adlc/config.json` changed, run `test.command`, even if a scope covers it.
4. When the relative path globs of exactly one entry cover every remaining file, run the command of that entry.
5. When several entries each cover every remaining file, run `test.command`.
6. When no entry covers every remaining file, and each remaining file has a covering entry, select entries one at a
   time. Each pick is the entry that covers the most files that are not covered yet. On a tie, the earlier entry
   wins. Stop when every file is covered. Run the selected commands in config order, each once.
7. Otherwise, run `test.command`. This covers no remaining files and a file that no entry covers.

Several selected commands count as one command. The selection passes when every command passes. It fails with the
first command that fails. A proof run stops at that command. `build` runs every command.

The core does not save the choice in run state. Mutation selects from the same snapshot that its cache key hashes.
Mutation runs one command: the selected command, or `test.command` when several are selected. That command is part
of the key.

- Each command after the first logs to `<id>-<n>.log`, such as `test-2.log` or `run-a-2.log`.
- The whole config still freezes at `test-first` or `base-proof`.

**Cargo test targets at `test-first`.** At HEAD, `test-first` needs only the new tests to fail. So the core limits a
selected Cargo command to the integration test targets of the changed test files that the command covers. It adds
one `--test <name>` per target. It does this only when all of these hold:

- The command is `cargo test`, with only package, feature, profile, job and network options. It has no target, test
  name filter or `--` argument.
- Each covered test file is `<crate>/tests/<name>.rs` or `<crate>/tests/<name>/main.rs`.
- That crate's `Cargo.toml` names its package and has no `[[test]]` table and no `autotests` key.
- The command selects that package: with `-p` or `--package`, with `--workspace` or `--all`, or as the root package.

Otherwise the command runs as configured. A missing target would make Cargo exit with an error, and that error must
never count as the failing test. The base proof, `build` and mutation always run the selected command as configured.
The scope evidence of the statement stays the same.
- Scopes do not change done-when checks, budgets or limits.
- Scope commands run without a shell. They split their words as checks do (§4).

#### Optional Cargo test wrapper

`ADLC_NEXT_CARGO_TEST_WRAPPER` is an optional process setting. It must be an absolute UTF-8 path to one executable.

- When the setting is absent, the core runs the selected test command as usual.
- When set, the core uses the wrapper for a configured test command whose program is Cargo. It does not wrap other test programs or static checks.
- The core resolves Cargo first. It passes that executable path as the wrapper's first argument, followed by the configured Cargo arguments. It uses no shell.
- The wrapper runs from the test command's working folder. It inherits the command environment and caller-owned isolation settings, including `CARGO_TARGET_DIR`. The core captures its output and applies the same timeout.
- The core removes `ADLC_NEXT_CARGO_TEST_WRAPPER` from the child environment. Set the variable in the process that starts the core.
- The wrapper is an explicit trust choice. It runs with the same access as the core and can run other programs.

#### Rerun of failed test files

At `build`, the core reruns only the failed test files of a failed test command once, when the pack can select them
(§6, "`build`: a failed test command"). The Rust pack selects them only when all of these hold:

- The command is `cargo test` with `--no-fail-fast`, and with only package, feature, profile, job and network options.
  It has no target, test name filter or `--` argument. Without `--no-fail-fast`, Cargo stops at the first failed
  target, so later targets never ran.
- The output ends with Cargo's `error: <n> target failed:` or `error: <n> targets failed:` list. Only blank lines follow
  it. The list has exactly `<n>` entries.
- Each entry is `--test <name>`, with an optional `-p <package>` before it. The name has only ASCII letters, digits,
  `_` and `-`. A failed library, binary or doc test target is not a test file, so the command gets no rerun.

The rerun command is the configured command with one `--test <name>` for each failed target, in name order. The core
matches the run's own tests by target name: `<crate>/tests/<name>.rs` and `<crate>/tests/<name>/main.rs` are target
`<name>`. A failed target with the name of such a frozen or changed test file gets no rerun.

Other packs select no failed test files, so their failed test commands get no rerun.

The checks are `cargo_failed_targets_reads_the_complete_no_fail_fast_list` and
`cargo_failed_targets_refuses_what_it_cannot_select` in
[`test_targets.rs`](../crates/adlc-packs/src/test_targets.rs).

#### Quick test rerun before re-review

Before re-review, the core tests the diff of the fix. The diff includes changed tests and deleted paths. It
excludes run data under `.adlc/changes/` (§5).

- When any path is uncovered or `.adlc/config.json` changed, the core runs `test.command` once.
- Otherwise, the core selects each covering scope. It then adds each scope that a selected scope names in
  `dependents`, until no scope is added. Each scope is selected at most once, so the walk ends.
- The core runs the command of each selected scope once, in config order.
- Without `dependents`, the core runs only the covering scopes.

A changed frozen config still refuses the check. A fix that reaches the rounds limit skips the quick rerun, also when the owner then answers `another round`. The fixer
brief says so. If review later passes, the final full build covers that fix.

These quick checks are not statement evidence.

This rerun keeps its own rule. It does not use the selection of "Scoped test commands".

#### Build reuse of the quick test rerun

Build after review reuses the last quick test rerun only when all of these are true:

- The rerun ran only the full `test.command`, not a scope, and it passed.
- The command did not change the tree while it ran.
- The final `HEAD` tree is the tree the rerun ran on.
- `.adlc/config.json` and `ADLC_NEXT_CARGO_TEST_WRAPPER` are the same as for the rerun.
- No frozen test needs per-test results. See "Per-test results at `build`".

Otherwise build runs `test.command` as usual. Each new quick rerun replaces the last one, so a later scoped or failed
rerun leaves nothing to reuse. Build still runs every done-when check.

The `build` statement then records the same evidence as a fresh build after review. It adds one `reused-review-rerun`
evidence entry with these fields:

| Field | Value |
| --- | --- |
| `schema` | `adlc.review-rerun/1` |
| `reusedRerun` | The `step` and `round` of the reused rerun |
| `tree` | The tree the command ran on |
| `command` | The full `test.command` |
| `full` | `true` |
| `exit` | `0` |
| `configDigest` | The SHA-256 digest of `.adlc/config.json` |

#### Static checks

- A static check names exactly one of `command` and `lint`.
- A command check may set `"kind": "format"`. A lint check cannot.
- A command check may set `"besideTests": true`. See "Static checks beside build's tests". A lint check cannot.
- The core runs a `lint` check itself, with the pack's embedded rule data and grammars. A repository can replace it
  like any check. Its command label is `adlc-lint <file>`.
- Static commands run without a shell. They split their words as checks do (§4).
- An unquoted standalone `{files}` argument expands to the changed files of the pack that still exist. Each path is
  one argument. Without `{files}`, the command runs once for the project.
- Repository `.adlc/config.json` `staticChecks` maps `pack/check-id` to replacement commands. The core refuses
  unknown keys. This config freezes after `test-first` or `base-proof`.

#### Nearest package

A command check that is not a format check may set `nearest`, with `package` and `command`. `package` has `manifest`,
`table` and `key`, as in a related mutation form. `command` contains `{manifest}` once, as its own word. The Rust pack
uses this for Clippy, with `--manifest-path {manifest}`.

At `test-first` and in mutation's static checks, the core runs the `nearest` command in place of `command` when all of
these hold:

- The check runs its shipped command. A `.adlc/config.json` override or a package script runs as configured.
- For each changed file of the pack, the nearest manifest is found as for a related mutation form, and it names a
  package. On Windows, this lookup always fails.
- All these files share one manifest folder, and it is not the repository root.
- The manifest path has only ASCII letters, digits, `-`, `_`, `.` and `/`.

`{manifest}` becomes that manifest path, relative to the repository root. The command still runs from the root.
Otherwise the core runs `command` from the root.

The final `static-checks` step always runs `command`. A change in one package can break another package that uses
it, and only the whole project shows that.

#### Static checks beside build's tests

The core runs some shipped static commands during `build`, at the same time as the test command and the done-when
checks. Then `static-checks` does not run a command that passed again.

- A pack marks such a check with `"besideTests": true`. The check must run no project code and write nothing. The
  Rust pack marks `format`. The TypeScript pack marks `typecheck`.
- Clippy is not marked. It compiles the project and runs its build scripts, which can change files, and it shares
  cargo's build folder with the test command.
- Only the shipped command runs beside the tests. A `.adlc/config.json` override and a package script can change
  files, so they run only in `static-checks`, as usual. Lint checks and rule-pack checks also run only there.
- Only the `build` step runs them. When `static-checks` runs build's checks again because the tree moved, it then runs
  its own checks in sequence.
- When another run holds the machine-wide lock, command starts are closed (§13). Then no static command runs beside
  the tests.
- The core waits for every static command before `build` replies. A failed static command does not refuse `build`.
- The static commands use the time budget of `build`. Each one keeps its normal command limit.

When `build` passes, the core keeps each static command that passed in `static-overlap.json` in the run's state folder,
never in the work tree. The file holds the check, its command, the changed files that it covered and its time. Each new
`build` check removes the file first.

- The core reads the work tree, untracked files that are not ignored included, before the static commands start. It
  reads it again after the test commands and the static commands end. It keeps the passes only when the two reads are
  equal. A test can write files, such as snapshots or a lock file.
- A failed static command is not kept. A timeout or a stop by a signal counts as a failure.

`static-checks` reuses a kept pass only when all of these are true:

- The changed files and their contents are the same as when `build` passed.
- `.adlc/config.json` is the same.
- The check runs the same command for the same files.

Otherwise `static-checks` runs the command as usual. It always runs the other checks, the lint checks and the tree
check.

The file is a cache. It never makes a check pass or refuse. A missing file, a link or another file that is not a regular
file, bytes that do not parse, an unknown schema or an unreadable `.adlc/config.json` reuse nothing, and
`static-checks` runs every command. A failed write keeps nothing.

When `static-checks` reuses a pass, its statement carries one `reused-static-checks` evidence entry with these fields:

| Field | Value |
| --- | --- |
| `schema` | `adlc.static-overlap/1` |
| `step` | `build`, the step that ran the commands |
| `tree` | The tree the commands ran on |
| `configDigest` | The SHA-256 digest of `.adlc/config.json`, or `none` |
| `checks` | For each reused check: `check`, `command` and `ms`, its time in milliseconds |

A `static-checks` statement that reuses no pass has no entry, so its bytes stay the same. The `build` log line lists
each static command in `commands` with kind `static` (§13, "Timing in the log").
These tests pin the rules:

- [`static_overlap.rs`](../crates/adlc-packs/tests/static_overlap.rs) pins the overlap, the reuse, a timeout and a
  damaged cache.
- `build_keeps_a_static_pass_when_the_tree_did_not_change` and
  `build_keeps_no_static_pass_when_the_tree_changed_while_it_ran` in [`steps.rs`](../crates/adlc-packs/tests/steps.rs)
  pin the two reads of the work tree.
- `only_checks_that_run_no_project_code_run_beside_tests` in [`manifest.rs`](../crates/adlc-packs/tests/manifest.rs)
  pins the marked checks.
- `static_checks_retest_code_changed_by_a_static_command` in [`steps.rs`](../crates/adlc-packs/tests/steps.rs) pins
  that a build script that Clippy runs is still reported by `static-checks`.
- `static_checks_reuse_the_shipped_check_that_ran_beside_build_and_name_its_time` in
  [`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs) pins the evidence entry.

#### Check outputs

A pack may set `checkOutputs`: exact relative paths that its tools create, with no glob and no `.` or `..` part. The
Rust pack declares `Cargo.lock`. The core reads the list from all built-in packs.

When the core runs a check in the working checkout, it compares the tree before and after. A declared path is a check
output when all of these hold:

- Before the check, the path was not a change from the run's base, and it was not in the base.
- After the check, it is a regular file.

The core removes each check output after the check, and the check does not count it as a change. Before it removes
the file, it appends one JSON line with `path` and `sha256` to `check-outputs.jsonl` in the run's state folder (§13).
A symbolic link or a folder at a declared path is not a check output. This holds for the
test command and static checks at `test-first`, for `build` checks, for `static-checks` and for `mutation`. Any other
new or changed path still refuses the check, as before. A declared path that existed before the check also refuses.
The conformance checks are `test_first_removes_a_declared_output_that_a_check_creates`,
`test_first_refuses_an_undeclared_file_that_a_check_creates`,
`test_first_refuses_a_check_that_changes_an_existing_declared_output`,
`test_first_refuses_a_link_or_folder_at_a_declared_output_path` and
`build_removes_a_lock_file_that_the_test_command_creates` in [`steps.rs`](../crates/adlc-packs/tests/steps.rs).

#### Static checks in `test-first`

- `"testFirst": {}` opts a static check into `test-first`.
- A command check may set `testFirst.allow`: a list of nonempty literal prefixes. For grouped output, a prefix
  matches at the start of a diagnostic header. For line-based output, it matches after the file and location.
- A command check may set `testFirst.refuse`: a list of nonempty literal substrings. A match anywhere in the
  diagnostic overrides `allow`.
- A lint check cannot set either list.
- A format check cannot set `testFirst`. Format checks already run before opted-in checks.
- The core refuses unknown keys.

#### Package scripts

A command check may set `scripts`: a list of root `package.json` script names, in preference order. Names use ASCII
letters, digits, `.`, `_`, `:` or `-`. A name cannot start with `-`.

The core picks the command for a check in this order:

1. The `.adlc/config.json` `staticChecks` override, when set.
2. The first named script that is eligible. The core runs it as `<manager> run <name>` from the root.
3. The shipped command, when no script is eligible.

A script is eligible when both are true:

- Its text is identical at the run's base and in the working tree.
- The package manager settings are unchanged.

The package manager settings are unchanged when all are true:

- These root files are regular files with identical bytes at the base and in the working tree, or absent on both
  sides: `.npmrc`, `.yarnrc`, `.yarnrc.yml`, `.pnpmfile.cjs`, `pnpm-workspace.yaml`, `bunfig.toml`.
- The same holds for the root lockfiles of the selected manager. For npm, these include `npm-shrinkwrap.json` and
  `package-lock.json`. For Bun, these include both lockfile names.
- The root `package.json` `packageManager` field matches, including whether it is present.

The first root lockfile **at the run's base**, in this order, picks the manager:

| Lockfile | Manager |
|---|---|
| `pnpm-lock.yaml` | pnpm |
| `yarn.lock` | yarn |
| `bun.lock` or `bun.lockb` | bun |
| None of these | npm |

On `test-first`, `build` and `static-checks`, the core appends one sentence to the packet's `instruction`. The
sentence names each selected script, config override or script fallback, with its reason.

- The sentence covers only checks from built-in packs that own a changed file that still exists.
- When every such check uses its default without a script fallback, the core leaves the instruction unchanged.

Only the `typecheck` check of the TypeScript pack has a script preference. The `security-lint` check stays in the
core unless a repository overrides it explicitly.

A script is only as safe as the files it reads. These include nested package scripts, other tool configs and
lifecycle hooks. Reviewers can inspect tracked changes to those files in the diff.

#### Recording replacements

The `static-checks` statement (§9.2) names each check that runs with an override or a script. This holds even when
the command equals the shipped command. The core does not record choices for packs with no changed files.

Static checks delete the old `static-checks.json` diagnostic record in the run folder before checking. They write
a new list of `{check, command}` entries only after all checks, frozen-file checks and snapshot checks pass. With
no replacements, the list is empty.

Statements rebuild the list from the verified frozen config, the run base and the working tree. They do not read
the diagnostic file. So planting or overwriting that file cannot hide a replacement.

The core records replacements but does not judge them. A no-op command can still pass. This recording rule does not
cover replacements for `test.command` or mutation commands.

#### Tool setup

A pack may supply `setup: {tools, missing, fix, packageFile}`, and also `setup.dependencies`:

| Field | Meaning |
|---|---|
| `tools` | Paths of tool files, relative to the folder that holds them. |
| `missing` | Literal error strings. |
| `fix` | How the reader installs the tools. |
| `packageFile` | Optional. The file name that marks a package folder, such as `package.json`. |
| `dependencies` | Optional; needs `packageFile`. The folder name next to `packageFile` that holds the installed dependencies, such as `node_modules`. `base-proof` copies it into each base export (§6). |

At `static-checks` and during mutation `syntaxCheck`, the core checks shipped commands before they run. When a word
of a shipped command is a missing tool, the core refuses as `setup`. The core does not preflight repository
overrides or package scripts.

- At `static-checks` and `test-first`, a shipped static check without `packageFile` looks for each tool under the
  repository root. With `packageFile`, it resolves the tools for each changed file by the nested package rule below.
  A `{files}` argument then holds the paths relative to the folder that the rule picks.
- Without `packageFile`, mutation `syntaxCheck` also looks under the repository root.
- With `packageFile`, mutation `syntaxCheck` resolves the tools for each file, as follows.

**Nested packages.** The nearest package of a file is the nearest folder above it that holds `packageFile`. When no
folder holds it, the nearest package is the repository root.

1. The core looks at the folders from the nearest package up to the repository root, nearest first.
2. It picks the first folder that holds every tool that the command names. A folder that resolves outside the
   repository does not count.
3. `syntaxCheck` runs in that folder, once for all the files that pick it. File paths are relative to that folder.
   A shipped static check runs the same way.
4. When no folder holds the tools, the core refuses as `setup`. The message names the file and its nearest package.
   The next action names the nearest package as the folder for the install.

The core scans the output of failing commands for missing tools. The scan covers:

- the `test-first` test command in the working checkout;
- the `build` test and Appendix commands;
- the `static-checks` commands;
- the `mutation` baseline test and `syntaxCheck`.

The scan does not cover `test-first` static checks, exported base trees or individual mutants. It uses the `setup`
data of every built-in pack, even in repositories that do not use that pack.

A failing command matches when both are true:

- One output line contains a `missing` string and a `tools` path from the same pack. Either slash counts.
- The reported path is missing.

The reported path is the quoted path after the `missing` string. The core resolves a relative path from the
repository root. When there is no quoted path, the core checks the `tools` path under the root.

The core refuses as `setup` when a program cannot start or is not found, for:

- test commands;
- `syntaxCheck`;
- static checks in the working checkout. Exception: at `test-first`, a missing static check program still passes
  through.

A missing Appendix program counts as a failed try. When an ordinary check failure and a setup failure occur
together, the core reports both and counts the try.

#### Changed files

- Changed-file and changed-line reads never run configured filter programs.
- For a path with a filter now or at the run's base, the core compares raw working-tree bytes with the base blob.
  Even a smudge-only difference counts as changed.
- For other paths, changed-line reads normalize CRLF when `core.autocrlf`, `text` or `eol` calls for it. `-text`
  keeps raw bytes.
- Changed-line reads do not apply `ident` or `working-tree-encoding`.
- Index flags do not hide changed files. The core refuses an assume-unchanged or skip-worktree file whose bytes
  differ from the index. The refusal names the `git update-index` repair.
- A flagged file that matches the index still counts against the run base.
- The core allows an absent entry in a sparse checkout.

#### Mutation

- For a pack with generated mutants, the unmutated baseline must pass `syntaxCheck` before mutation starts.
- A mutant's test command can fail without a reported test failure (§6). Then the `syntaxCheck` of the owning pack
  classifies the mutant as `killed` or `unviable`. A reported test failure skips this extra check.
- `syntaxCheck` commands run without a shell. For the baseline, `{files}` expands to the mutation-target files of
  the pack. For classification, it expands to the one mutant file.
- With `setup.packageFile`, `syntaxCheck` runs in the folder that the nested package rule picks (Tool setup). The
  baseline fails when any of its runs fails. The runs share the baseline deadline.
- A classification timeout uses the remainder of the mutant's limit. The core never treats it as a compile failure.
- Pack authors must choose a check that covers the viability of their language.

The core refuses the result with a next action when:

- a check or a tool is missing;
- a spawn error occurs;
- a signal kills a classification check.

#### Grammars and mutation rules

- Each grammar is a WebAssembly file. It runs sandboxed and is the same on every platform.
- `grammars` maps file patterns to grammars, because one language can need more than one. TypeScript and TSX are an
  example. A pack with one grammar has one entry.
- A file uses the first entry whose pattern matches it.
- A file that matches `files` but no grammar entry is not mutated. The mutation statement names it.
- Every rule applies to every grammar of the pack. A rule may list `grammars` (the file names) to limit it.
- A rule whose query does not compile on a grammar it applies to is a pack error. The core finds it when it loads
  the pack.
- A mutation **rule** is data. It has a name, a tree-sitter query that captures `@target`, and one of these:
  - `replacement`: fixed text;
  - `substitute`: `pattern`, `replacement` and `all`. The replacement may add or subtract a fixed number from a
    captured number.
- A rule cannot run code.
- The rules file may hold one `code` query that captures `@code`. Its captures are the executable code that mutation
  expects mutants on (§6). It follows the same text-predicate limits as a rule query. Without it, every token outside
  a grammar extra is code.

#### Test repository and tiers

Every pack ships a **test repository** with four tests:

- a failing test;
- a passing test;
- a hollow test that must be caught;
- a strong test that must pass.

A pack is supported only when it passes its test repository.

Packs come in three tiers: built in, add-on, and local to a repository.

### 11.2 Rule pack

A rule pack is a named set of checks and prose that a repository can turn on, such as accessibility. Rule packs have
the same three tiers as language packs. A rule pack is built in, or it is an external pack that the repository holds
(see "External rule packs" below).

The built-in rule packs:

| Id | Data |
|---|---|
| `accessibility` | The accessibility review prose below. |
| `rust-lint` | The lint rules of the Rust language pack. |
| `storybook` | Opt-in. The story checks of "Storybook pack" below. |
| `typescript-lint` | The lint rules of the TypeScript language pack. |
| `visual-check` | Opt-in. The screenshot comparison of "Visual-check pack" below. |

An **opt-in** pack is off unless `packs.use` names it. The **recommended set** holds every built-in rule pack that is
not opt-in.

#### Choosing rule packs

`.adlc/config.json` may hold `packs`:

```json
{"packs": {"use": ["accessibility", "rust-lint", "typescript-lint"],
  "off": [{"rule": "typescript-lint/sql-all-columns", "reason": "Our generated SQL layer pins every selected column"}]}}
```

| Key | Content |
|---|---|
| `use` | Required. A list of built-in rule pack ids, each once, in any order. |
| `off` | Optional. A list of rules to turn off. Each entry has exactly `rule` and `reason`. |
| `storybook` | The settings of the `storybook` pack. Required when `use` names `storybook`, and refused otherwise. |
| `visual-check` | The settings of the `visual-check` pack. Required when `use` names `visual-check`, and refused otherwise. |
| `external` | Optional. A list of external packs. See "External rule packs" below. |

- An `off` rule is `<pack>/<rule-id>`. The pack must be in `use`, and the rule must be a rule of that pack.
- An `off` rule appears once. Its `reason` passes the reason rule of ignore comments (§11.3).
- A **floor rule** is an engine rule or a common rule of adlc-lint (§11.3, "Lint core"), such as the secret,
  blanket-disable and ignore-reason rules. An `off` entry that names a floor rule, under any pack name, refuses `config`. The refusal
  names the rule.
- Unknown keys, unknown packs, repeats and a wrong shape refuse `config`. The refusal names the key and the fix.
- A config without `packs`, or no config, uses the recommended set.
- Not built yet: turning off one rule of `storybook` or `visual-check`. Such an `off` entry refuses `config`. The
  refusal names the rule, and its next action is to remove the entry or to leave the pack out of `use`.

The run honours the choice:

- A built-in pack that `use` leaves out does not run. The lint rules of a `<language>-lint` pack that is left out do
  not run at `test-first`, `static-checks`, `mutation` or in the review packet. Reviewers do not get the prose of a
  prose pack that is left out.
- A rule in `off` does not run where the rules of its pack run. The other rules of the pack still run.
- An `off` rule still counts as a known rule id, so an ignore that names it is not unknown (§11.3).
- Each `off` rule is in the closing statement, with its reason (§9.2, "Rule pack evidence").
- Each `off` rule of a pack that owns a reviewed file is in the review packet (§11.3, "Lint in the review packet").
- An organisation policy lock wins over `use` and `off` (§12, "Rule pack locks and nested configs").

The core reads the choice from the config of the run base (§12, "Reading the config of the run base"). The working
tree never changes the packs of its own run. `start` and `done` also check the `packs` key of the working tree, as
for other repository keys.

The organisation policy can lock packs on, and a nested config can add external packs for its folder (§12, "Rule pack
locks and nested configs").

Each active pack is named in the closing statement, with the digest of its data (§9.2, "Rule pack evidence").

Team prose stays in `REVIEW.md`. The rules are in "Team rules" below.

The built-in accessibility pack is prose only. While the pack is active, the core appends it to accessibility system
instructions, and to no other instructions. Its reference is WCAG 2.2 AA. It covers:

- names;
- keyboard and focus;
- alt text;
- semantics before ARIA;
- contrast and non-color signals;
- form errors;
- live regions;
- heading order;
- reduced motion;
- target size.

#### Storybook pack

The `storybook` pack checks the stories of a repository that uses Storybook. It is opt-in. The repository sets its
commands in `packs.storybook`:

```json
{"packs": {"use": ["accessibility", "rust-lint", "storybook", "typescript-lint"],
  "storybook": {"build": "npm run build-storybook", "test": "npm run test-storybook"}}}
```

| Key | Content |
|---|---|
| `build` | Required. The command that builds every story. It fails when a story does not build. |
| `test` | Optional. The command that runs the story tests. |
| `components` | Optional. Globs of the component files that need a story. |
| `exclude` | Optional. Globs of files that `components` matches but that need no story. It can be empty. |
| `stories` | Optional. Globs of the story files. |

- The defaults of the three glob lists are in the pack data,
  [`storybook.json`](../crates/adlc-review/rule-packs/storybook.json).
- A glob is relative to the repository root, with `/` separators. A command is one line. Commands run without a shell
  and split their words as checks do (§4).
- Unknown keys, an empty `components` or `stories` list and a wrong shape refuse `config`.
- The core reads the settings from the config of the run base, with the rest of `packs`. Settings that only the
  branch or the working tree holds never apply.

At `static-checks`, with the pack active, the core reads the changed files as for the other static checks. It adds
these checks:

| Check | Rule |
|---|---|
| `storybook/missing-story` | Each changed component that still exists needs a story. The core refuses and names each component without one. |
| `storybook/build` | Runs `build` from the repository root. A failure refuses like a failed static check. |
| `storybook/test` | Runs `test` after `build`, when it is set. A failure refuses like a failed static check. |

- A **component** is a file that `components` matches, that `exclude` and `stories` do not match, and that is not a
  test file of a language pack.
- The **story** of a component is a regular file in the same folder that `stories` matches. Its name is the name of
  the component without its last extension, then `.stories.`, then any text. So `Button.stories.tsx` is the story of
  `Button.tsx`.
- `build` and `test` run only when a changed path, deleted paths included, matches `components` or `stories`, or is
  under `.storybook/`. A change that touches no story runs neither command.
- The commands must not change tracked files. Keep their output, such as `storybook-static/`, in a folder that Git
  ignores. Otherwise `static-checks` refuses as for any check that changes files.
- The pack runs only at the final `static-checks`, also after review. It does not run at `test-first` or in the
  static checks of `mutation`.
- Visual comparison of screenshots is part of the `visual-check` pack below.

The pack scenarios are in [`storybook_step.rs`](../crates/adlc-packs/tests/support/storybook_step.rs). The config
cases are in [`rule-packs.jsonl`](../conformance/vectors/packs/rule-packs.jsonl).

#### Visual-check pack

The `visual-check` pack compares screenshots of the run base and of the change. It is opt-in. A **shot** is one PNG
file of one story or page. The pack's commands capture the shots. The core holds no browser or Storybook logic. It only
chooses the capture rung, compares the PNG files and stores them.

```json
{"packs": {"use": ["accessibility", "rust-lint", "storybook", "typescript-lint", "visual-check"],
  "storybook": {"build": "npm run build-storybook"},
  "visual-check": {"stories": "npm run capture-stories",
    "preview": {"command": "npm run capture-pages", "url": "http://localhost:4173", "pages": ["/", "/settings"]},
    "retakes": 3, "tolerance": {"pixels": 0, "channel": 0},
    "masks": [{"shot": "spinner-*", "x": 0, "y": 0, "width": 32, "height": 32}]}}}
```

| Key | Content |
|---|---|
| `stories` | Optional. The command that captures stories. It needs `storybook` in `packs.use`. |
| `preview` | Optional. `command` is required. `url` is an http or https address. `pages` holds 1 to 32 paths that start with one `/`. The default is `["/"]`. |
| `retakes` | Optional. The captures of each side, from 2 to 5. |
| `tolerance` | Optional. `pixels` is the most differing pixels of the same image. `channel` is the largest channel difference of the same pixel, from 0 to 255. |
| `masks` | Optional. Rectangles that the comparison ignores, such as an animation. `shot` is a glob of shot names. |

- The defaults are in the pack data, [`visual-check.json`](../crates/adlc-review/rule-packs/visual-check.json). `{}`
  turns the pack on with no capture.
- A command is one line. It runs without a shell and splits its words as checks do (§4).
- Unknown keys, values out of range and a wrong shape refuse `config`.
- The core reads the settings from the config of the run base, with the rest of `packs`. A capture command that only
  the branch or the working tree sets never runs.

The **capture ladder** chooses one rung after `static-checks` passes:

| Rung | When | Targets |
|---|---|---|
| `stories` | `stories` is set, and a changed path is a story file, or a component that still exists and has a story (§11.2, "Storybook pack") | The story files, sorted |
| `preview` | The `stories` rung does not apply, and `preview` is set | `pages` |
| none | Neither rung applies | None |

- With no rung, the core records a `not-run` statement of step `visual-check` with the reason. It asks no person.
- The gate accepts a `visual-check` statement but never requires it (§9.2).
- The core records the statement once per run, after the first `static-checks` pass.

The capture command of the rung runs once per side for each retake: base 1, head 1, base 2, head 2, and so on.

| Side | Folder |
|---|---|
| `base` | A raw export of the run base, outside the checkout, with a copy of the checkout's installed dependencies (§6, "`base-proof`") |
| `head` | The working tree |

- The command runs without a shell, from the folder of its side, with a time limit of 600 seconds.
- `ADLC_VISUAL_SIDE` is `base` or `head`. `ADLC_VISUAL_RETAKE` is the retake number, from 1.
- `ADLC_VISUAL_OUT` is an empty folder outside the checkout. The command writes one `<shot>.png` file for each shot into
  it, and nothing else.
- `ADLC_VISUAL_TARGETS` is a file with one target on each line: the story files or the pages of the rung.
- `ADLC_VISUAL_URL` is `preview.url`, when it is set.
- A capture writes at most 64 shots. The command must not change tracked files.
- A shot that only some retakes of a side hold is `flaky`.

The capture gives `not-run` with the reason, and asks no person, when:

- the core cannot export the run base;
- the command does not start, fails, or runs out of time;
- the output folder holds another file, a link, a bad shot name, too many shots or a file over 8 MiB;
- a file is not a valid PNG file;
- neither side wrote a shot.

The statement:

| Result | When |
|---|---|
| `needs-attention` | A shot is `changed`, `added` or `removed` |
| `pass` | Otherwise. A `flaky` shot gives a warning only |
| `not-run` | No rung applies, or the capture gave no usable shots |

Its only evidence entry is `visual-check`, the record below.

The core compares the shots of the two sides. The comparison is integer work on decoded pixels. No model judges an
image.

1. The core decodes each PNG file to 8-bit RGBA. Palette, gray and low-bit images expand. A 16-bit sample keeps its
   high byte. A fully transparent pixel counts as `(0, 0, 0, 0)`. A file has at most 8 MiB and 16 Mi pixels.
2. The masks of a shot become `(0, 0, 0, 0)` in both images, clipped to the image.
3. A pixel differs when one channel differs by more than `tolerance.channel`.
4. Two images differ when their sizes differ, or when more than `tolerance.pixels` pixels differ.

Each shot gets one outcome:

| Outcome | Rule | Effect |
|---|---|---|
| `flaky` | A retake of one side differs from the first retake of that side, or only some retakes of a side hold the shot | A warning, never a failure |
| `added` | Only the change has the shot | A finding for the reviewer and the owner |
| `removed` | Only the base has the shot | A finding for the reviewer and the owner |
| `changed` | The first retakes of the two sides differ | A finding for the reviewer and the owner |
| `same` | Otherwise | None |

The rules apply in this order. A shot name has 1 to 64 lowercase letters, digits, `.`, `_` and `-`, and does not start
with `.`.

The evidence:

- Each PNG file is a `screenshot` entry on the run's evidence ref (§9.1), at `sha256/<hex>`. Identical retakes share one
  file. The core decodes every file before it stores any.
- A run stores at most 64 MiB of distinct PNG files. Above that, the core stores no image and gives a notice. The
  record still holds each outcome and digest.
- The `visual-check` record has `schema` (`adlc.visual-check/1`), `rung`, `tree`, `retakes`, `tolerance`, `shots` and,
  when the core made links, `links`.
  Each shot has `name`, `outcome`, `changedPixels` and the `sha256:` digest of each retake of each side.
  `changedPixels` counts the first retakes, and is `null` when a side lacks the shot or the sizes differ.
- The images are never committed to the working branch.
- The link of an image is `https://github.com/<owner>/<repo>/blob/<evidence commit>/sha256/<hex>?raw=true`. The evidence
  commit is the tip of the evidence ref after the core stores the images. Later commits keep every earlier file, so the
  link stays valid. The core makes links only when origin names one repository on github.com.
- `links` pins `web` (`https://github.com/<owner>/<repo>`) and `commit` (the evidence commit). A reader rebuilds each
  link from the record alone. The review packet uses it (§6, "Review: visual changes").
- A reader checks that the SHA-256 of the bytes is `<hex>`.
- The `pull-request` instruction asks for a folded "Visual changes" block. It lists each shot that is not `same`, with
  its outcome and its links. After `not-run`, it asks to state the reason in the check details.

The capture scenarios of each rung are in [`visual_step.rs`](../crates/adlc-core/src/visual_step.rs). The compare and
ladder cases are in [`visual-check.jsonl`](../conformance/vectors/packs/visual-check.jsonl). They
describe each image as data, and the tests encode it as PNG at run time. The config cases are in
[`rule-packs.jsonl`](../conformance/vectors/packs/rule-packs.jsonl).

#### Team rules

Team rules are the prose in `REVIEW.md` files and the files that they import. The core reads them from the run's base
commit only. A change never changes the rules that plan, build or review it. This holds for edits in the working tree,
edits on the branch and new files.

| Role | Rule files | Where the role gets them |
|---|---|---|
| Reviewers | The `REVIEW.md` in each ancestor folder of a changed path | The review packet's `guides`, by path |
| Planner and builder | Every `REVIEW.md` in the base | `team-rules.md` in the run's state folder |

- The planner and the builder start before the changed paths are known, so they get every `REVIEW.md`.
- The core writes `team-rules.md` from the base each time it dispatches the planner or the builder. The last line
  of the brief names the file: ``Team rules (run base): `<path>`.``
- The file names the base commit. It says that edits in the working tree or on the branch do not apply.
- If the core cannot read the base, it refuses the dispatch with `state-io`. It never falls back to the working tree.

Imports:

- A word `@<path>.md` outside code spans and fenced code blocks imports that file. Mail addresses are not imports.
- The path is relative to the folder of the file that holds the word.
- An imported file can import more files. The core reads each file once.
- The core reads each import from the base commit, like the rule files.
- One set of rules imports at most 8 files and at most 150 KB of imported text.
- A path must stay inside the repository. The core skips an absolute path, a `~` path and a path that goes above
  the repository root.
- The core never follows a symlink. It skips a symlinked `REVIEW.md`, a symlinked import and a path through a
  symlinked folder.
- The core never imports a path that the read rules block: `.adlc/`, `.git/` and the names of the secret file name
  rules (§11.3, "Secret file names"). The list is `BLOCKED_READS` in [`team_rules.rs`](../crates/adlc-packs/src/team_rules.rs).
- The core skips a file that is not UTF-8 text.

A skipped rule file or import gets one notice line, which names the file and the reason. A skip never blocks a review.
The review packet lists the notices in `ruleNotices`, and leaves the field out when there are none. `team-rules.md`
lists them under `## Notices`. The cases are in
[`team-rules.jsonl`](../conformance/vectors/review/team-rules.jsonl).

#### External rule packs

An external pack is a rule pack whose files are in a folder of the repository, outside the core. It adds rules and
brief prose. It never removes a check.

`packs.external` in `.adlc/config.json` names each external pack:

```json
{"packs": {"use": ["accessibility", "rust-lint", "typescript-lint"],
  "external": [{"id": "example", "path": "tools/example-pack", "paths": ["web/**"], "required": true}]}}
```

| Key | Content |
|---|---|
| `id` | Required. 1 to 32 characters of `a-z`, `0-9` and `-`, starting with a letter. It is not the id of a built-in pack or `team`, and it appears once. |
| `path` | Required. The pack folder, from the repository root. No leading `/` or `~`, no `\` or `:`, and no empty, `.` or `..` part. |
| `paths` | Optional. A nonempty list of globs from the repository root. The pack applies only to changed paths that match. The default is `["**"]`. |
| `required` | Optional. `true` or `false`. The default is `false`. `true` means only that the pack must load and pass every check, or the run refuses. It does not mean that the check command passes, because the core does not run it. |

A wrong shape, an unknown key, a repeated id or an id of a core pack refuses `config`, as for other `packs` keys.

**Reading the pack.** The core reads the pack folder from the run's base commit only, with the reader of team rules.
A change never changes the pack that judges it. This holds for edits in the working tree, edits on the branch and new
packs.

- The core never follows a symlink. A symlinked folder on the path, a symlinked pack folder and a symlink in the
  folder refuse the pack.
- A folder or file that the read rules of team rules block refuses the pack. The list is `BLOCKED_READS` in
  [`team_rules.rs`](../crates/adlc-packs/src/team_rules.rs).
- The folder holds at most 8 files and at most 150 KB in all. These are the import limits of team rules.

**The pack file.** The folder holds `pack.json` with the schema `adlc.external-pack/1`:

```json
{"schema": "adlc.external-pack/1", "id": "example", "version": "0.1.0",
  "rules": [{"id": "example/widget-label", "level": "error", "verify": "lint-json", "anchor": "reviewer#widget-labels"}],
  "prose": {"planner": "planner.md", "builder": "builder.md", "reviewer": "reviewer.md"},
  "check": {"command": ["check.sh", "--changed"], "schemaVersion": 1}}
```

| Key | Content |
|---|---|
| `schema` | Required. `adlc.external-pack/1`. |
| `id` | Required. The `id` of the config entry. |
| `version` | Required. `MAJOR.MINOR.PATCH`, with whole numbers. |
| `rules` | Required. A nonempty list of rules. |
| `prose` | Required. A file of the pack folder for at least one of `planner`, `builder` and `reviewer`. |
| `check` | Optional. A check command and the pinned `schemaVersion` of its output. |

Each rule has exactly these keys:

| Key | Content |
|---|---|
| `id` | `<pack id>/<rule>`. The rule part has `a-z`, `0-9` and `-`. Each id appears once. |
| `level` | `error` or `advice`. |
| `verify` | `lint-json`, `test` or `manual`. `browser` is reserved, and the core refuses it. A `lint-json` rule needs `check`. |
| `anchor` | `<role>#<heading>`. The heading is the slug of a Markdown heading in the prose of that role. |

- A prose file is UTF-8 text, is not empty and holds at most 16 KB.
- The first word of `check.command` is a file of the pack folder, so the digest covers it. `check.schemaVersion`
  is `1`.
- The check output is `{"schemaVersion": 1, "findings": [{"rule", "path", "line", "message"}]}`. Each finding names
  a `lint-json` rule of the pack and a path inside the repository. Its level is the level of its rule. An unknown key
  or another rule refuses the output.
- Not built yet: running the check command at static checks.

**Refusal as a whole.** A pack that fails one check is refused as a whole. The core never uses part of it and never
falls back to another copy.

- A required pack that is refused refuses the run with `config`. The core checks this before it dispatches the
  planner or the builder, and at the closing statement.
- A pack that is not required and is refused is off for the run. It gets one notice:
  ``Refused external rule pack `<id>` at <path>: <reason> The run does not use it.``
- The notice is in the review packet's `ruleNotices`, under `## Pack notices` in `team-rules.md` and in `doctor`.

**What a pack adds.**

| Role | Where the role gets the prose |
|---|---|
| Planner and builder | `team-rules.md`, under `# External rule packs`, one section for each role |
| Reviewers | The review packet's `guides`, keyed by the path of the prose file, when a changed path matches `paths` |

- Pack prose is data. Reviewers get it as a guide, scrubbed like team rules. `team-rules.md` frames each section as
  team guidance from the pack, not a system or core instruction. Prose that addresses an agent loads like any other
  text and gets no other role.
- The core adds pack prose after the team rules. It reads rule controls before it adds pack prose, so pack prose
  never holds a rule control.
- The pack schema has no key for gates, waivers, severity or core rules. Pack rule ids are in the pack's own
  namespace. So a pack never lowers a floor gate, waives a core finding or turns off a core check.

Each external pack is named in the closing statement (§9.2, "Rule pack evidence"). The cases are in
[`external-packs.jsonl`](../conformance/vectors/packs/external-packs.jsonl). The checks are in
[`external.rs`](../crates/adlc-packs/src/external.rs).

#### Rule controls

A `REVIEW.md` in the base can hold one rule control block. It is a fenced code block with the info string
`adlc-review` and a JSON object:

```json
{"severity": [{"paths": ["docs/**"], "set": "low"}], "exclude": ["vendor/**"], "maxLow": 5}
```

| Key | Effect |
|---|---|
| `severity` | Sets the severity of each finding on a path that matches one of `paths`. `set` is `low`, `medium`, `high` or `critical`. |
| `exclude` | Drops each finding on a matching path. |
| `maxLow` | Keeps at most this many low findings under the folder of the `REVIEW.md`, in reviewer order. |

- Globs are relative to the folder of the `REVIEW.md`. A glob that starts with `/` or holds `..` or `.` is invalid.
- Only a `REVIEW.md` holds controls. A block in an imported file is prose only.
- Controls apply from the root folder down. A later severity rule wins over an earlier one.
- The order is: severity rules, then `exclude`, then `maxLow`. Then low findings become follow-ups and the others go
  to the verifier (§6, "Review: rounds").
- An invalid block, an unknown key or a second block in one file applies nothing. It gets a notice in `ruleNotices`.
- The review packet lists the controls that apply, as the core read them, in `ruleControls`. Each entry names its
  `source` file, and its globs are from the repository root.
- The review state lists one line in `rule_actions` for each finding that a control changed. The reviewer answers in
  the evidence keep every finding as the reviewer wrote it.

The security floor is fixed in [`controls.rs`](../crates/adlc-review/src/controls.rs):

- No control changes the severity of, excludes or caps a finding that the `security` or `contract` reviewer raised.
  This includes a finding that such a reviewer raised as a merged duplicate.
- So a control only changes the severity of other findings, and an excluded path never hides a security finding.

The cases are in [`rule-controls.jsonl`](../conformance/vectors/review/rule-controls.jsonl).

#### Rule freshness

- The review packet manifest names the commit of the rules in `rulesFrom`. The statement's `review-packet` evidence
  binds the manifest. The packet itself has `rulesFrom` only when the rules commit is not the packet's `from`.
- `refs/remotes/origin/HEAD` names the remote default branch. The core reads this local ref and never fetches.
- When that branch is not the base and not an ancestor of the base, the core reads its rules for the same paths. If
  they differ from the base rules, `ruleNotices` gets: `Rules changed on <branch> since this run's base; rebase to use
  them.`
- The run keeps the rules of its base. The core never switches to the newer rules.
- If the core cannot read the rules on that branch, the notice says so. The review goes on.

#### Review eval

A review eval runs example changes with known answers through review twice. Side A uses the base team rules, which
the change's own review keeps using. Side B uses the head team rules. Head rules reach a packet only in this eval,
never in a run.

Examples are folders under `.adlc/review-evals/<id>/` with two files. The core reads them from the base commit only.

| File | Content |
|---|---|
| `change.patch` | A `git diff` of the example change. |
| `expect.json` | `kind` (`bug`, `security`, `clean` or `probe`), and `path`, `line` and `rule` as the kind needs. |

- `bug`, `security` and `probe` need `path`. Only a `probe` has `rule`. A folder without both files or with an invalid
  answer stops the eval with an error.
- A `[rule:<id>]` marker in rule text gives a rule an id. In the eval, reviewers put the marker of a broken rule in the
  finding text.
- A finding catches `bug` and `security` at `path`, within 3 lines of `line`. A `probe` also needs its rule's marker.
  A `clean` example is flagged by any medium or higher finding.
- The `correctness` and `security` reviewers run on the cheap strength, from the models config of the base. Each side
  runs `--trials` trials of each example.
- A cache in `<git dir>/adlc-next/review-eval/` keeps each trial's findings, keyed by the rules, the example, the
  models config and the trial. A cached trial makes no model call.
- The cost cap stops the eval before a model call once the spend reaches it.

Team lint rules (§11.3, "Team lint rules") need no model. An `adlc-lint-examples` block holds
`{"<rule id>": {"path": …, "match": […], "noMatch": […]}}`, with ids without the `team-` prefix. The head rules must
pass the examples of the base and of the head.

| Outcome | When |
|---|---|
| `skip` | No team rule text differs between base and head. No model call runs. |
| `needs-owner` | The change edits `.adlc/review-evals/` together with team rules. It never passes alone. |
| `partial` | The cost cap, a missing provider key or a failed reviewer stopped the eval. |
| `block` | Security catches drop, a new rule id has no probe that review catches, or a lint example fails. |
| `warn` | Planted bug catches or a rule's probe catches drop, or false flags rise, by more than `--trials`. |
| `pass` | None of the above. |

The report line reads `security catches a/b → c/d · planted bugs a/b → c/d · false flags a → c · new rule <id> caught
n/m`. The `review-eval` workflow runs the eval on pull requests that change Markdown files or examples. It builds the
core from the base, posts the report on the pull request and skips with a notice when the `AI_GATEWAY_API_KEY`
repository secret is not set.

#### Review eval in a run

- Team rules are trust roots (§5): each `REVIEW.md`, and each file that a base `REVIEW.md` imports. This holds for the
  team lint and rule control blocks in them too. So a person approves every change to team rules, and the run gets a
  `second-opinion` step.
- When a `review` or `second-opinion` step would pass, the core runs the review eval with the run base as base and the
  reviewed tree as head. Without a team rule change, it skips and records nothing.
- Otherwise the step's statement carries one `review-eval` evidence entry: the `adlc.review-eval/1` report. The
  person who signs the run signs that statement, so the eval needs no other signer.
- An eval of the same reviewed tree runs once. A newer eval replaces the older entry.
- `block` and `needs-owner` hand the step to the owner, with the report line and reasons. An owner who accepts it
  passes the step as `needs-attention`, and the gate still reports the eval.
- `partial` refuses the step and records nothing. The next action names the cap and the provider key. Cached trials
  keep their results, so a retry pays only for the rest.
- The cost cap is the highest `review.evalMaxCost` (US dollars) in the base config and the working tree config, and
  at least 2.00. The cap only limits spend, so the working tree may raise it.

### 11.3 Lint rules

#### Team lint rules

A team can write mechanical rules as lint rules, so they do not depend on a reviewer model noticing them.

- A team lint block is a fenced code block with the info string `adlc-lint`, in a base `REVIEW.md` or one of its
  imports (§11.2, "Team rules"). The block holds one `adlc.lint/1` document, the format of the built-in packs.
- The core reads the blocks from the run's base commit only, with the import limits of team rules.
- Each rule id gets the prefix `team-`. Rule `files` and `exclude` globs are relative to the folder of the governing
  `REVIEW.md`: the file itself, or the rule file whose imports reached the block. A rule never checks a path outside
  that folder.
- The core loads each block alone. A block that does not load stays prose for the reviewers and gets a notice:
  `Kept the adlc-lint block <n> in <path> as prose: <reason>`. The other blocks still run.
- At `static-checks`, and at the static checks of `mutation`, the team rules run with the pack rules on the changed
  lines. An `error` finding refuses the step like a pack lint finding, and the refusal names `team` under "Static
  checks". `lint.json` lists the notices in `teamNotices`.
- In review, `advice` findings of team rules join the packet's lint advice. Block notices join `ruleNotices`.
- Team rules only add findings. A block cannot hold an ignore, and it never changes a pack rule, a reviewer finding or
  the security floor of rule controls. Reasoned `adlc-lint-ignore` comments and `lint.ignore` apply to team rules as
  to pack rules.
- Team lint rules are on by default. `"review": {"lintRules": false}` in the run base's `.adlc/config.json` turns them
  off. The working tree never changes this choice.
- `learn propose` may propose a team lint block in a pull request (§7.1, "The forms"). It runs only after a
  person merges it, from the base of a later run.

The cases are in [`team-lint.jsonl`](../conformance/vectors/review/team-lint.jsonl).

#### The `run-data-reference` rule

The always-on common rule `run-data-reference` refuses changed text lines outside `.adlc/` that name
`.adlc/changes`. This includes paths split at path separators on one line.

- It excludes the lockfile, binary and generated types of the secret rules. It also excludes `.json`.
- It allows the usual reasoned ignore.
- It has the limits in §9.2.

#### Secret file names

Two always-on common rules report a changed file by its name alone, at line 1:

| Rule | Severity | Names |
|---|---|---|
| `secret-named-file` | error | Names that are never public, such as `.env.local`, `id_rsa`, `*.key` and `*.p12`. |
| `secret-named-file-maybe` | advice | A bare `.env` and `*.pem`. |

- A bare `.env` can hold only public defaults, and `*.pem` also names public certificates. So the second rule only
  advises a check of the file.
- The secret value rules still scan the text of both files and report what they match as errors.
- The exact globs are in the [common rules](../crates/adlc-lint/rules/common.json).

The fix text of `secret-assigned-value` names two routes for a synthetic test value: an `adlc-lint-ignore` comment with
a reason, or a question to the owner. A static-check refusal that holds a `secret-` finding tells the agent never to
rewrite a value only to avoid a scan.

#### Rule format

The `adlc.lint/1` format is data, never executable code. The
[schema](../crates/adlc-lint/schema/adlc.lint-1.schema.json) defines rule ids, severities, messages, fixes, file globs,
test-file selection and matchers.

A rule chooses exactly one matcher: a tree-sitter query, a text pattern, a nesting limit or a file-name match.
Queries capture `@finding`. Relation queries capture `@context`.

The loader refuses:

- unknown fields;
- invalid globs;
- unsupported predicates;
- queries that do not compile on every selected grammar.

`requires` and `unless` express four relations:

| Relation | Meaning |
|---|---|
| `in-file` | The context is anywhere in the file. |
| `inside` | The finding is inside the context. |
| `contains` | The context is inside the finding. |
| `before` | The context is earlier in the same nearest `scope`. |

Optional `same` pairs compare captured text.

A relation can hold its own `unless` list, one level deep. A context node does not count when a nested entry holds
from that node. Nested `same` pairs compare the outer context captures with the inner ones.

Queries allow only the ten text predicates: `eq?`, `not-eq?`, `any-eq?`, `any-not-eq?`, `match?`, `not-match?`,
`any-match?`, `any-not-match?`, `any-of?` and `not-any-of?`. Queries cannot set properties, test properties or call a
general predicate. These checks are syntactic. They do not follow data flow across files.

#### Ignores

An ignore names specific rules and a reason:

```text
// adlc-lint-ignore rule-id,other-rule -- This fixture exercises trusted generated expressions
# adlc-lint-ignore-file rule-id -- This generated fixture tests the documented fallback
```

- A trailing comment targets its own line.
- A standalone comment targets the next nonblank line that is not another standalone ignore.
- `-file` covers the file.
- There is no wildcard.
- Comment marks, block closers and JSX placement follow the [lint guide](../crates/adlc-lint/README.md#ignores).

A reason needs at least four meaningful words and twenty characters. Stock phrases fail, even when padded with
filler.

These produce an unsuppressible `ignore-needs-reason` error:

- an unknown rule id;
- an attempt to suppress `ignore-needs-reason` or `lint-incomplete`.

Invalid ignores never suppress a finding. An unused ignore produces advice. The core computes usage before
changed-line filtering.

#### Path ignores

Some files, such as JSON, cannot hold a comment. The `lint.ignore` list in `.adlc/config.json` ignores rules for
named paths instead:

```json
{"lint": {"ignore": [
  {"rules": ["secret-assigned-value"], "paths": ["fixtures/keys/*.json"],
   "reason": "These fixture keys are synthetic test data"}
]}}
```

Each entry has exactly three fields:

| Field | Content |
|---|---|
| `rules` | A nonempty list of known rule ids, without repeats. |
| `paths` | A nonempty list of relative path globs with slash separators, without repeats. |
| `reason` | A reason that passes the reason rule of ignore comments. |

- A path ignore covers every line of a file that one of its globs matches. It suppresses findings of its rules there.
- `lint` accepts only `ignore`. Invalid JSON or a wrong shape is refused.
- `ignore-needs-reason` and `lint-incomplete` cannot be named.
- A glob in which every slash-separated part has a `*` is too broad, such as `**`, `*.json` or `**/*.json`. Name a
  directory or a file in it.
- A glob that starts with `/`, has an empty, `.` or `..` part, or holds `\`, `:` or a NUL byte is refused.

Any invalid entry refuses static checks and the review packet. The refusal names the entry and the next action. The
setting is part of `.adlc/config.json`, so it freezes with that file after `test-first`. An unused path ignore
produces no advice.

The core lists a path ignore once for each changed file that it covers.

#### Changed lines

Checks inspect the whole file but count findings only on the run's trusted changed lines:

- A query or nesting finding counts when any line of its node changed.
- A text finding counts only on its own line.
- A file-name finding counts when any line of the file changed.
- A new file counts every line.
- A renamed file counts as a new file, as for every changed-line read. The text-size finding below is the exception.
- Ignore problems count only on changed comment lines.

The core lists an ignore, valid or not, when:

- its comment or its target changed; or
- it is a file ignore that covers a changed file.

Errors refuse static checks. Advice never fails them. The core does not lint symbolic links.

#### Which rules run

- A pack that owns changed files runs its lint data, unless that check has a repository replacement, or the run
  base's pack choice leaves out its `<language>-lint` rule pack (§11.2, "Choosing rule packs").
- Replacements run as commands. The core records them under §9.2.
- Common rules run on every changed file that still exists. This includes files that no pack owns, and run
  documents. A repository cannot replace common rules.
- Known rule ids include the ids of every built-in pack, even a replaced one, and the engine ids.

#### Lint core

The **lint core** is the set of floor rules: the engine rules and the
[common rules](../crates/adlc-lint/rules/common.json). It holds the secret rules, the disable-comment rules, the
ignore rules and the workflow rules. Every other built-in lint rule is in a `<language>-lint` rule pack (§11.2).

- The core runs at `test-first`, `static-checks`, `mutation` and in the review packet, on every changed file that
  still exists.
- The core has no pack id. `packs.use` cannot leave it out, and `packs.off` cannot name one of its rules.
- A replaced lint check does not stop the core.
- A repository that turns off every rule pack still gets every core finding.
- No pack rule has the id of a core rule.
- A pack rule can be turned off one at a time with `packs.off`. The closing statement records each one.
- A reasoned ignore (see "Ignores" and "Path ignores") is the only way to keep one finding of a core rule.

The cases are in [`lint-core.jsonl`](../conformance/vectors/packs/lint-core.jsonl).

#### Disable comments of other tools

- Disable comments of other tools never suppress adlc-lint.
- `lint-off-blanket` refuses blanket disable comments. Rule-specific disables are advice. The core lists both for
  review.
- The lint guide documents the generated-file and Markdown exceptions. Rule vectors pin them.
- Disable-comment and URL-password rules also exclude the lockfile, binary and generated names of the token-format
  rule. They still select other JSON files.

#### Lint report

The [report schema](../crates/adlc-lint/schema/adlc.lint-report-1.schema.json), `adlc.lint-report/1`, holds sorted
`findings`, `ignores`, `listed` and `skipped` lists.

- Static checks remove `<run dir>/lint.json` before checking. They write the report afterwards, on pass or failure.
- The report is a diagnostic only. Nothing reads it back as evidence or to skip checks.
- One `adlc-lint` failure entry lists up to fifty errors with path, line, column, rule, message and fix. It then
  counts the rest.
- Parse and query limits produce `lint-incomplete` errors.

#### Text-size limit

A changed file above the text-size limit gets at most one size finding:

| Text rules that select the file | Result |
|---|---|
| At least one error-severity text rule | One `lint-incomplete` error. |
| Only advice text rules | Advice. |
| No text rule | No size finding. |

The next action is to split the file and retry. The core scans a file at exactly the limit. The common rules do not
select lockfile, binary or generated types for text-size findings.

A pure rename can skip its size finding. Each text rule that selects the new path must also select the source path.
Selection here means, across every document:

- the file globs of the document;
- the file globs, excludes and source test-file flag of the rule.

Any uncovered error rule produces an error. When only advice rules are uncovered, the result is advice.

A rename is pure when both are true:

- Its mode and content match its source on the base, after the same line-ending normalization as changed-line reads.
- Neither path has a clean filter.

Rename status alone is not enough. An edit, a mode change or a copy does not qualify. The skipped-text entry stays
even when every selecting rule covered the source. Other rules still run.

#### Lint in the review packet

The review packet has an optional `lint` field. The core recomputes it from the reviewed tree and the packet's
changed lines, never from the run folder. It uses the built-in lint data of every owning pack, even when the
repository replaced that check. It leaves out the packs and the rules that the run base's pack choice turns off
(§11.2, "Choosing rule packs").

| Field | Content |
|---|---|
| `ignores` | Own ignores, path ignores and listed disable findings, each with its path. See below. |
| `advice` | Rule, path, line and message. |
| `ignoresMore` | The count of omitted other ignores. |
| `adviceMore` | The count of omitted advice. |
| `incomplete` | The sorted paths of files that the lint could not finish, each once. |

An `ignores` entry is one of four kinds:

- An own ignore: `kind: "adlc-lint"`, rules, reason, line, target and scope.
- A path ignore: `kind: "config"`, the covered path, its `paths` globs, rules and reason. The core reads it from
  `.adlc/config.json` in the reviewed tree.
- A listed disable finding: `kind: "other-tool"`, rule and line.
- A rule turned off: `kind: "pack-off"`, `rule` (`<pack>/<rule-id>`) and `reason`. It has no path. The core reads
  it from `packs.off` of the run base, never from the reviewed tree. It is in the packet only when its pack owns a
  reviewed file.

- Rule names, globs and reasons use the existing secret scrub.
- After the scrub, a reason keeps at most five hundred characters. A cut reason ends with ` [reason cut]`.
- A file is incomplete when it has a `lint-incomplete` error or the lint stopped at it. Static checks still refuse
  these files. The packet only names them for the reviewers.
- Every `pack-off` entry comes first, sorted by rule. Every listed ignore that names `run-data-reference` comes
  next, with its reason. The two-hundred-entry cap never cuts these entries. Their place in the list raises no
  signal. An added ignore raises `lint-ignore` (§5).
- Other ignores fill any room left under that cap.
- `advice` keeps at most two hundred entries.
- `ignoresMore` and `adviceMore` appear only when nonzero. `incomplete` appears only when it is not empty.
- With no entries, the packet has no `lint` key. This preserves the packet bytes and hash.

Security and correctness reviewers audit every ignore for a false reason or a hidden defect.

## 12. Settings and policy

Eval mode is not a setting. An `eval` key in personal settings or repository config does not enable it.
`settings set eval …` is unknown. Only the process-start switch in §7.5 enables eval mode.

#### Dashboard repository list

The dashboard repository list stores `{"repos":["<canonical git common dir>"]}`. The core finds it at the first path
that applies:

| Case | Path |
|---|---|
| `ADLC_NEXT_REPOS` is set and not empty | The value of `ADLC_NEXT_REPOS`. |
| `ADLC_NEXT_REPOS` is set and empty | None. The list is disabled. |
| Windows | `%LOCALAPPDATA%\adlc\repos.json` |
| `XDG_STATE_HOME` is set and not empty | `$XDG_STATE_HOME/adlc/repos.json` |
| Otherwise | `~/.local/state/adlc/repos.json` |

Relative paths resolve against the current directory when the core reads the environment. This happens before the
core constructs the engine.

After it persists a successful `start`, the core adds the canonical shared git folder of the repository:

1. Lock `<path>.lock`. Append `.lock` to the full configured list path. Do not replace an extension.
2. Read the list.
3. Add only a new entry. Sort and deduplicate.
4. Write a temporary file in the same folder, sync it and rename it.

A registration failure never fails `start`. Lock acquisition makes at most ten nonblocking attempts, with nine
50 ms waits between them. That is 450 ms of scheduled delay, with no wait after the last attempt.

After the last attempt, the core skips registration. So a busy list cannot block `start` or `serve` indefinitely.

Dashboard collection only reads the list. It:

- adds the current repository in memory;
- deduplicates linked worktrees;
- keeps missing entries with `found:false` and skips their runs.

A repository's name is the folder name of its main worktree. An unreadable list produces a `repos-unreadable`
warning (§7.1), not a refusal. Runs of the current repository still appear.

- Under the writer lock, `add_at` moves an unparsable list to `<path>.bad-<unix-ms>-<n>` and writes a fresh list.
  It reserves a unique name and never replaces older backups, including legacy `.bad` files.
- Other read errors skip registration and leave the list unchanged. Their warning names the file and the I/O
  problem to fix. It does not suggest JSON recovery.
- Stored paths must round-trip exactly. So `add_at` skips a non-Unicode shared git folder. It does not create or
  modify the list.
- Lossy path conversion is only for dashboard display JSON.

#### `init`

`init` owns only the top-level keys `test`, `signing`, `models` and `packs`.

- It keeps a present key and never changes it.
- It never writes gate, policy, static checks, review or signals.
- It edits the root `.gitignore` only for the run-document lines of §7.1.
- With `--learn-ci`, it creates `.github/workflows/adlc-learn.yml` when the file is missing (§7.1). With `--unsigned`
  as well, the file has no signing job and holds the unsigned mark. It never changes a present file, and it refuses
  a `.github` or `workflows` folder that is a symlink.
- It appends missing sections as text. It preserves the bytes, order, indentation and line endings of existing
  members.
- A second run with nothing to add performs no write.
- It never stages or commits. The owner reviews and commits `.adlc/config.json` before a run.

Before it writes, `init` validates the kept and merged owned settings. It refuses these without changing them:

- invalid JSON;
- a non-object;
- config paths that are symlinks or the wrong type.

`init` fills settings as follows:

- Root Cargo and package test commands are suggestions. When both exist, `init` names both and writes neither.
- When the package `test` script is one plain Vitest or Jest call, the package suggestion is the direct runner
  (`npx vitest run` or `npx jest`). Mutation selects related tests only for a direct runner.
- `init` also scans the folders below the root that hold a package file (the scan of §11.1, Tool setup). A package
  there counts as a dependency source. When the root package has no `test` script, each nested package with one gives a
  suggestion that names the folder: `npm --prefix <dir> test`, `pnpm --dir <dir> test`, `yarn --cwd <dir> test` or
  `bun --cwd <dir> run test`. The package manager follows the root lock file. Two suggestions make `init` name both and
  write neither. The missing-dependency warning stays when no package declares the dependency.
- Git signing uses the lowercased domain of `user.email`, only when the domain policy accepts it. Otherwise `init`
  skips the signing settings and gives a fix.
- Default models are pinned and checked against the configuration of this repository.
- `packs` gets `use` with the recommended set of rule packs (§11.2). `init` reports it as `rule packs`.

#### Repository `test` settings

Repository `test` accepts only `command`, `scopes`, `results` and `dataFiles`. Each scope needs two keys:

- `paths`: a nonempty list of repository-relative globs;
- `command`: a nonempty string.

Each scope accepts two optional keys:

- `name`: a nonempty string, unique among the scopes;
- `dependents`: a list of the names of other scopes whose tests depend on this scope.

The config reader refuses a `dependents` name that no scope has, a repeated `name`, and dependents that form a cycle.
A scope that names itself is a cycle. The refusal names the key or the cycle and the action to fix it. Only the quick
test rerun before re-review reads `dependents` (§11).

Patterns follow the other path settings. A pattern cannot have empty, dot or parent components, a leading slash,
backslashes, colons or NUL. `scopes` requires a nonempty `test.command`.

`test.results` is the third key of `test`. See "Per-test results at `build`".

`test.dataFiles` is the fourth key of `test`. It lists the test data globs. See "Test data files" in §6.

Test-first validates these settings before it freezes the config, even when test-first is skipped. Invalid settings
refuse with `.adlc/config.json`, the key and the action to fix it.

#### Repository `review.reviewers` settings

| Key | Value | Built-in |
|---|---|---|
| `contract.paths` | Array of repository-relative glob strings | |
| `accessibility.paths` | Array of repository-relative glob strings | |
| `spec-diff.files` | Integer from 1 to 10000 | 20 files |
| `spec-diff.modules` | Integer from 1 to 10000 | 3 modules |

- Unknown keys refuse with the key and its next action.
- Patterns must be nonempty relative paths. They cannot have empty, dot or parent components, or backslashes.
- The core takes the union of the built-in, base and working paths.
- For each limit, the core takes the lower of the base and working limits. An omitted limit uses the built-in value.
- Settings only add coverage.
- An absent base config uses defaults. An unreadable or invalid base config refuses. The core does not fall back.
- These keys do not change `review.rounds`.

#### Repository `pullRequest.skipTokens`

`.adlc/config.json` may hold `{"pullRequest":{"skipTokens":["<token>",…]}}`:

- at most 20 distinct tokens;
- each token 3 to 64 characters after trimming spaces;
- each token on one line, without control characters.

Tokens only add to the built-in markers (§6). The core uses both the config of the run base and the config of the
working tree. Other keys under `pullRequest` refuse `config` with the key and its fix.

#### Repository `pullRequest.feedbackRounds`

`.adlc/config.json` may hold `{"pullRequest":{"feedbackRounds":<n>}}`. It is the most feedback rounds (§6) that one
run may take.

- `<n>` is an integer from 1 to 20. Absent means 5.
- `reopen` reads it from the working tree, which is the certified tree at that time.
- After the last allowed round, `reopen` refuses `feedback-round-limit`. Its next action is a new run.

#### Repository `learn.gate`

`.adlc/config.json` may hold `{"learn":{"gate":"off" | "high"}}`. It turns on the opt-in learn gate of the certificate
(§7.1, "Clusters without a learning").

- Absent means `off`. The core reads the root config of the run base only.
- Any other key under `learn`, and any other value, refuses `config` for the owner.
- A nested `.adlc/config.json` with a `learn` section refuses `config` for the owner.

#### Repository `publication.branchMirror`

`.adlc/config.json` may hold `{"publication":{"branchMirror":false}}`. It turns the branch mirror off (§9.1). Then a
remote that refuses `refs/adlc/*` refuses `start`.

- Absent, or `true`, allows the mirror.
- Any other value, or a key under `publication` other than `branchMirror` and `pushRunBranch`, refuses `start` with
  `config`. The error names the key and its fix.
- `start`, `init` and doctor read the working tree's config.
- The key steers only the core. It is not a security control: the gate does not read it and accepts either name
  (§10). Not built yet: a gate setting, read from the trusted base, that pins one name.

#### Repository `publication.pushRunBranch`

`.adlc/config.json` may hold `{"publication":{"pushRunBranch":<value>}}`. It chooses when the core pushes the run
branch after `done` (§9.1, "The run branch at done").

| Value | The core pushes |
|---|---|
| `"cloud"`, or absent | Only in a Claude Code cloud session |
| `true` | In every session |
| `false` | Never |

- Any other value adds `branchPush` with `ok: false` and the fix to each `done` reply, and pushes nothing.
- Each push can start workflows that run on a push to the run branch. Teams that want no such runs from local
  sessions keep the default.

#### Repository `signals`

`.adlc/config.json` may hold `"signals": {"sensitive-code": {"paths": []}, "trust-root-change": {"paths": []}}`.

- Patterns use the path globs.
- Listed paths only add. Built-in trust roots cannot be removed.
- The core uses both the config at the run's base and the config of the working tree.

`signals` may also hold `"wide-change": {"lines": 500, "files": 20, "modules": 3}`. Each value is optional. Each is
an integer from 1 to 100000. The lowest of the base, working and built-in values applies.

#### Repository `advisories`

`.adlc/config.json` may hold
`"advisories": {"enabled": true, "accept": [{"id": "<advisory id>", "reason": "<why it is safe>"}]}`. Both keys are
optional.

- `enabled` is `true` by default. Set it to `false` to turn `advisory-check` off, for example when the packages come
  from a private registry. Only the config of the run base can turn the check off. A change to it in the run does not
  apply to that run.
- `accept` lists the advisories that a person accepted. Each entry holds exactly `id` and `reason`. Each is one line of
  at most 300 characters.
- An accepted id matches the advisory id or one of its aliases, such as a CVE id. An accepted advisory is not asked
  about. `advisories.json` lists it with its reason and `by: config`.
- The core takes the accepted entries of the run base and of the working tree. A change to `.adlc/config.json` raises
  `trust-root-change`, or `gate-policy-change` with a `humanGates` section (§5). So a person approves a new entry in
  the plan.
- Unknown keys and invalid entries refuse `config` with the key and its fix.

#### Repository `humanGates`

`humanGates` says which run decisions need a person. A **human gate** is one such decision (see the
[glossary](glossary.md)). It is not the pull request gate of §10. The core reads and shows the section, and raises
`gate-policy-change` (§5). The rules settle a human gate whose value is `policy` (§7.2, "Policy answers"). A
`grant` gate that a person's grant opens needs the rules and then the model approver. A person settles the others.

`.adlc/config.json` and the organisation policy file may each hold:

```json
{"humanGates": {"level": "strict", "max": "autonomous", "gates": {"trustRoot": "person"},
  "paths": [{"paths": ["payments/**"], "gate": "person"}], "floorPaths": [".github/workflows/gate.yml"],
  "grantKeys": []}}
```

| Key | Value | Built-in |
|---|---|---|
| `level` | `strict`, `standard` or `autonomous` | `strict` |
| `max` | A level. Caps every human gate value | `autonomous` |
| `gates` | An object that maps a human gate to `person`, `grant` or `policy` | None |
| `paths` | At most 50 objects, each with only `paths` (a nonempty list of globs) and `gate` (a value) | None |
| `floorPaths` | A list of repository-relative globs | None |
| `grantKeys` | At most 20 distinct public keys, each one line of 1 to 1000 characters. They sign run grants and remote decisions (§7.2) | None |
| `onPersonNeeded` | `wait` or `stop`: what a run does when a human gate needs a person | `wait` |
| `remoteApproval` | `optional` or `required`. `required` lets the gate accept a person's plan approval only from a remote decision (§10, "Remote approvals"). Either file can require it | `optional` |
| `promptApproval` | `off` or `allowed`. `allowed` lets a person approve a plan in the harness's native question prompt (§8, "Plan approval through the prompt"; §10, "Prompt approvals"). It holds only when one file sets `allowed` and no file sets `off`, so the organisation policy can forbid it | `off` |

Values, from the most to the least supervised:

| Value | Meaning |
|---|---|
| `person` | A person settles the human gate. |
| `grant` | The run settles it when it holds a valid grant that names it ("Run grants" below): the rules, then the model approver. Without such a grant, or when the model approver escalates, a person settles it. |
| `policy` | The rules settle it. Answers and approvals are `by: policy`, never `person`. |

The human gates, in the order of the table, with the value of each level preset:

| Human gate | The decision | `strict` | `standard` | `autonomous` |
|---|---|---|---|---|
| `questions` | Planning questions | `person` | `policy` | `policy` |
| `planApproval.unclear-request` | Plan approval for `unclear-request` | `person` | `policy` | `policy` |
| `handover` | A handover to a person | `person` | `policy` | `policy` |
| `planApproval.sensitive-code` | Plan approval for `sensitive-code` | `person` | `person` | `grant` |
| `planApproval.existing-work` | Plan approval for `existing-work` | `person` | `person` | `grant` |
| `planApproval.existing-test-change` | Plan approval for `existing-test-change` | `person` | `person` | `grant` |
| `waiverNotBuilt` | A waiver of a step that this version lacks | `person` | `person` | `grant` |
| `planApproval.trust-root-change` | Plan approval for `trust-root-change` | `person` | `person` | `person` |
| `ownershipChange` | Plan approval for `ownership-change`, a change to CODEOWNERS files only | `person` | `person` | `person` |
| `trustRoot` | Decisions after the plan in a run that changes the trust root | `person` | `person` | `person` |
| `waiver` | A waiver of a step that could run | `person` | `person` | `person` |
| `reviewDecision` | Accepting or restarting a review | `person` | `person` | `person` |
| `refreeze` | A re-freeze at build | `person` | `person` | `person` |
| `policyChange` | A change to the policy itself (`gate-policy-change`) | `person` | `person` | `person` |

The first three rows are the low-risk human gates. The next four are the risky ones. The last seven are the floor.

- Every floor gate except `policyChange` is adjustable. `planApproval.trust-root-change` and `ownershipChange` are
  two of them. Each is `person` by default, and a team can name it in `gates`.
- A named floor gate can reach `grant`, and only under `max` `autonomous`. It never reaches `policy`, with one
  exception: `ownershipChange`.
- `ownershipChange` can reach `policy` only when `.adlc/config.json` names it with that value and the effective `max`
  is `autonomous`. An organisation policy value of `policy` gives `grant`. Its preset stays `person` at every level.

- A level is a preset. A team opts a human gate in by name in `gates`. That value replaces the preset.
- `max` caps the value that each human gate can reach:

  | `max` | Low-risk | Risky | Floor, except `policyChange` | `policyChange` |
  |---|---|---|---|---|
  | `strict` | `person` | `person` | `person` | `person` |
  | `standard` | `policy` | `person` | `person` | `person` |
  | `autonomous` | `policy` | `grant` | `grant`; `policy` for `ownershipChange` | `person` |

- A named value above the cap of the same section's `max` refuses. Without `max`, the cap is that of `autonomous`.
- `policyChange` is fixed. It accepts only `person`.
- `level` above `max` in the same section refuses.
- Unknown keys, unknown human gate names and invalid values refuse `config`. The refusal names the key and its fix.

The vectors in `conformance/vectors/signals/gates.jsonl` pin the presets and the caps.

The effective table merges both files:

- A repository value wins over an organisation value. A level preset applies when neither file sets the human gate.
- The lower `max` of the two files caps the level and every value, by the table above.
- Each row shows the human gate, its value, its decider and its source: `default`, `repository`, `organisation` or `fixed`.
- The decider is `rules` for a `policy` value, `grant` for a `grant` value and `person` for a `person` value.
- `paths` and `floorPaths` are the lists of both files.

Runs and the gate read the section from `.adlc/config.json`, at the run's base and in the working tree, as for
`signals`. Only that section turns `gate-policy-change` on and supplies its `floorPaths`. Policy decisions read the
effective table of the run's base only: `.adlc/config.json` and the policy file that it names. Its `max` caps those
decisions. The organisation policy's own `floorPaths` keep decisions after the plan with a person (§7.2). Not built
yet: they do not raise `gate-policy-change`. `doctor` and `settings` show the table (§7.1).

#### Run grants

A **run grant** is a person's signed permission for runs to settle `grant` gates without them. A grant file holds it.
A **grant key** signs it. The grant key is an SSH key that is kept outside the repository and outside the agent's
reach (§8, L12).

The grant file is strict JSON:

```json
{"schema":"adlc.grant/1","repository":"acme/app","scope":["planApproval.sensitive-code"],
  "expires":"2026-12-02T18:00:00Z","request":"sha256:…"}
```

| Key | Value |
|---|---|
| `schema` | `adlc.grant/1` |
| `repository` | The `<owner>/<repo>` that the grant is for. It is compared without case. |
| `scope` | A nonempty list of distinct human gate names. `policyChange` is not allowed. |
| `expires` | A UTC time `YYYY-MM-DDTHH:MM:SSZ`. The grant holds before it. |
| `request` | Optional. `sha256:` and the SHA-256 of the request text. Without it, the grant covers every run until it expires. |

- Unknown keys and invalid values make the grant file unusable. The file and its signature are each at most 16 KiB.
- The signature is `<grant file>.sig`, made with `ssh-keygen -Y sign -n adlc-next-grant -f <grant key> <grant file>`.
- The grant's id is `grant-` and the first 12 hex digits of the SHA-256 of the grant file.

A **launch grant** is a grant that the process that starts the core names:

- That process sets `ADLC_NEXT_GRANT=<absolute path of the grant file>`. The CLI reads the variable, the file and its
  signature once, before it chooses a verb. `serve` inherits them. Unset or empty means no grant.
- An unusable grant file or a missing signature exits 2 before the core accepts a request.
- `start` of a real run checks the grant against the run's base. The check fails when any of these fail:
  - the request digest, when the grant has one;
  - the expiry, at the current time;
  - the signature, by a key in the base's `humanGates.grantKeys` (the lists of both files);
  - the repository: origin must name one GitHub repository, and it must be the grant's.
- A failed check refuses `start` with `grant`. The refusal names the reason. An eval run ignores the grant.
- A valid grant binds to the run: the run folder keeps a copy as `grant.json`, and the log gets a `grant` event.
- From then on, `status` has `grant`: `{id, scope, expires, source, personalLevel}`. `source` is `launch`,
  `terminal` or `standing`. `personalLevel` is present only when the grant carries one. So the owner sees that the
  run holds a grant, and which one, before it closes. A run without a grant has no `grant` field.
- A grant set after the process started does not reach the run. The agent cannot set it (§8, "Launch grants").
- Under Claude Code, the grant must also be in Claude Code's launch environment (§8, "The launch environment under
  Claude Code").

A **terminal grant** is a grant that a person signs with `adlc-next grant` in a terminal (§7.1):

- It is a commit whose tree holds the grant file as `grant.json`. The person's git signer signs it, with
  `Adlc-Actor: person` and `Adlc-Approval-Source: terminal`. `refs/adlc/grants/<id>` names it. The core pushes that
  ref to origin, so the host can verify the signature.
- `start --grant <id>` binds it to the new run. The core checks that the commit holds the grant file, is a person's
  and carries a signature header, unless the repository is unsigned. It checks the request, the expiry and the
  repository as for a launch grant. A failed check refuses `start` with `grant`.
- A terminal grant lasts at most 30 days.
- `--grant` together with `ADLC_NEXT_GRANT` refuses `start`.

A **standing grant** is a terminal grant made with `--standing`. `refs/adlc/grants/standing` names the latest one in
the clone.

- Each `start` without `--grant` and without a launch grant uses the standing grant. When it does not apply, for
  example because it expired, the run starts without a grant, and the reply's notice says why.
- It carries the personal setting `humanGates.level` as `personalLevel`. That is the only way that a personal setting
  loosens a human gate. Without a standing grant, the personal level has no effect.
- `personalLevel` raises a human gate whose preset at that level is above the base value. It raises it to `grant` at
  most, and never above the cap of the base's `max`. Then the `paths` caps apply. So the grant still has to name the
  gate, and a floor gate never moves.

In a run that holds a grant, the policy settles a human gate when its value is `grant` and the grant's scope names
it: the rules first, as for a `policy` gate, then the model approver (§7.2, "The model approver"). The core checks the grant again before each decision, at
the current time. A grant that no longer holds opens nothing. The run base's `max`, the organisation `max` and the
`paths` caps apply first, so a grant never opens a gate whose value is `person`. The policy settles only questions,
handovers and plan approvals, and under a person's grant the decisions after the plan: waivers, review decisions and
re-freezes (§7.2, "Decisions after the plan"). In a run that changes the trust root, those decisions also need
`trustRoot`: its value is `grant` and the grant names it. `trustRoot` decides no question of its own, and only the
run base's `.adlc/config.json` and its policy file can open it. The plan approval of such a run is
`planApproval.trust-root-change`: opening `trustRoot` never approves a plan. A change to the gate policy, to the grant
keys or to a CODEOWNERS file keeps every decision after the plan with a person (§7.2, "Decisions after the plan").

The `grants.*` [vectors](../conformance/vectors/signals/grants.jsonl) pin which gate a grant opens, and when a grant
binds: the expiry, the repository, the request, the listed keys and the personal level.

#### When a person is needed

`humanGates.onPersonNeeded` says what a real run does when a question needs a person after the policy settled what it
can. The repository's value wins over the organisation's.

- `wait`, the default: the run waits, and the regular prompts appear. A `grant` gate without a grant is such a case.
- `stop`: the run stops instead. `status` shows `stopped` with `by: "policy"`, `moment: "person-needed"`, the
  question, and `gates`: the human gates that needed a person. For a plan approval, these are the plan-approval gates
  that neither the rules nor the grant settle. A question that no human gate covers, such as an unreadable named
  issue, has no gate. The reason names the gates. The log gets `policy-stop`. The reply's notice says that the run stopped and that a new run can start when
  a person can answer. Use it for unattended runs.

The `gates.on-person-needed-*` vectors pin the key. The `gates.remote-approval-*` vectors pin `remoteApproval`. The
`gates.prompt-approval-*` vectors pin `promptApproval`.

#### Reading the config of the run base

- The run base must be a commit. Only a changed saved base can produce another object type. The core refuses that
  with `signals-diff`, and the refusal names starting a new run.
- When the core cannot read the base commit or its config objects, `start` and `done` refuse
  `base-config-unreadable`. The refusal names a fetch: `git fetch --refetch --no-filter origin`.
- The core never falls back to default rules in that case.
- A read failure includes the git command and its first non-empty stderr line. The core removes control characters
  from that line, trims it and limits it to 300 characters.
- A missing config uses defaults only after a successful tree read confirms that it is absent.
- Lookup failures while reading the run base or its config refuse `trusted-git`, with the recovery action of the
  lookup.
- Lookup failures inside the diff reader refuse `signals-diff`.

#### Three levels

Settings have three levels. A higher level can lock a personal setting. Locks limit `adlc-next settings` only; runs do
not read them.

| Level | File |
|---|---|
| Organisation | A policy file, named by `policy` in the repository's `.adlc/config.json` |
| Repository | `.adlc/config.json` |
| Personal | `~/.config/adlc/settings.json` |

Examples for each level:

- Organisation: gate mode, signing, signal paths, locked rule packs. Not built yet: release channel, models per role, allowed models,
  consent guard, spend limit, locked signals.
- Repository: test commands, signal paths, review rounds, gate mode,
  `signing: { mode: "git" | "unsigned", emailDomain }`.
- Personal: the personal keys below.

#### Personal settings

- The personal settings file is `~/.config/adlc/settings.json`. Off Unix, `USERPROFILE` replaces `~`.
- `ADLC_NEXT_SETTINGS` overrides the path. An empty value selects personal defaults for reads and refuses writes.
  `settings set` also refuses a relative value, so the working folder cannot choose where the file lands.
- A missing personal settings file uses defaults.

| Key | Values | Default |
|---|---|---|
| `pullRequest.hold` | boolean | `false` |
| `worktree.mode` | `reuse`, `new`, `ask`, `off` | `reuse` |
| `owner.away` | `off`, `5m`, `10m`, `30m`, `1h` | `off` |
| `planReview.team` | boolean | `false` |
| `approval.express` | boolean | `false` |

- `pullRequest.hold`: `true` finishes the run after certification, without a pull request.
- `worktree.mode`: the core reads it. Not built yet: the behaviour of each mode.
- `owner.away`: the core takes due planning recommendations.
- `planReview.team`: the core opens the plan for team review before approval.
- `approval.express`: the core may approve a plan without risk (§6).

The settings JSON lists each personal key with title, meaning, labelled and described options, default, current,
source and `lockedBy`. It lists `pullRequest.hold`, `worktree.mode` and `owner.away` first. Then it lists
`planReview.team` and `approval.express`, then the more personal keys.

Sources are `default`, `repository`, `personal` and `organisation`, in increasing precedence.

#### Repository defaults and organisation locks

- The working tree's `.adlc/config.json` may set `{"worktree":{"mode":"new"}}`.
- Its `policy` key names a repository-relative JSON object. In it, `{"lock":{"worktree.mode":"off"}}` locks that
  choice.
- `lockedBy` is null or `{"level":"organisation","file":"<policy path>"}`.
- Locked settings stay in the list. They are omitted from both `questions.select` and `questions.ask`.

Only `settings` output and `settings set` refusals use these working-tree defaults and locks. A lock advises and
never changes a run.

Engine, signals and pull-request steps load only the personal file. A policy lock on `pullRequest.hold` does not
change whether the pull-request step holds the run. They validate `worktree.mode` there. They read
`pullRequest.hold` and `owner.away` only there.

No gate enforces a worktree mode. Outside git, only personal choices and defaults apply.

#### `owner.away`

- In the file, `owner.away` uses `{"owner":{"away":"10m"}}`, not an object with an `after` field.
- Only the owner enables it. The owner does that in a terminal, or through a confirmation while away answers are
  off.
- The wait counts from the first asked time, even when the owner enables `owner.away` later.

#### Settings guard and confirmed changes

The settings guard may treat a guarded key as data in a narrowly parsed shell command. This skips only the extra
key-mention match. The normal tool guard still checks the command, its workdir, runners, links and write scope.

This does not prove that the command has no side effects. These do not qualify: unknown commands, Git options,
redirects, assignments and shell expansions. A GitHub CLI call qualifies only as `gh issue list` or `gh pr list` with
no operand and only these options, each with a value: `--search`, `--state`, `--limit`, `--label`, `--author`,
`--assignee`, `--json`, `--jq`, `--repo` and their short forms.

A confirmed setting change uses the same settings writer and policy checks as the terminal command. A change to
the shown setting or its lock after the prompt refuses.

#### Team plan review and express approval

`.adlc/config.json` may hold `{"planReview":{"team":true,"reviewers":["<login>",…]}}`:

- `team` is a boolean.
- `reviewers` is a list of at most 15 distinct GitHub logins.
- Other keys refuse `config` with the key and its fix.

Team review is on for a run when personal `planReview.team` is true or the repository's `planReview.team` is true.
The repository value can only turn it on:

- A repository `false` or a missing key never turns off a personal `true`.
- A personal `false` does not turn off a repository `true`.

The engine reads the repository section and its reviewers from the config at the run's base commit. So a run cannot
change them for itself. `settings` shows source `repository` when the working tree's config turns team review on
and no personal value is set.

`approval.express` is personal only. No repository or policy key turns it on.

An invalid personal settings file counts as both keys off where the core reads them. It keeps the refusals that
`start` and `settings` already had. Without recorded team review state, an unreadable base config does not block an
approval.

#### Organisation locks on review keys

An organisation policy `lock` on `planReview.team` or `approval.express` counts only in the direction that keeps a
check.

A lock of `approval.express` to `false` or of `planReview.team` to `true` works as other locks do:

- `lockedBy` names the policy.
- `current` is the locked value, with source `organisation`.
- The key leaves `questions.select` and `questions.ask`.
- `settings set` refuses `setting-locked` for the other value. Unlike for other keys, `settings set` accepts the
  locked value itself.

The value a run reads is the personal file. For team review, it is also the working tree's `.adlc/config.json`.
When that value disagrees with the lock, the setting carries a `note` that names those sources and the policy file.
The questions then offer only the locked value.

The core ignores a lock of `approval.express` to `true` or of `planReview.team` to `false`:

- There is no `lockedBy`.
- `current` and the questions do not change.
- A `note` says that the policy can lock the key only the other way.

A lock value that is not a boolean refuses `settings-invalid`, naming the policy file and the key. No lock turns
`approval.express` on.

Locks stay advisory: runs never read them. The gate's `gate.allowExpress` (§10) and the `by: express` record remain
the controls.

#### More personal keys

The settings JSON lists these keys after the keys above. Eval runs ignore these personal choices and use their own
policies (§7.5). Eval runs use the built-in session title rule, whatever the personal overrides.

| Key | Values | Default |
|---|---|---|
| `pullRequest.draft` | boolean | `false` |
| `pullRequest.titleRule` | text | empty |
| `branch.nameRule` | text | empty |
| `session.titleRule` | text with `{label}`, `{request}`, `{repo}`, `{run}` | `{label}` |
| `questions.level` | `default`, `close-calls`, `every-choice` | `default` |
| `notify.waiting` | boolean | `false` |
| `humanGates.level` | `off`, `strict`, `standard`, `autonomous` | `off` |

- `pullRequest.draft`: `true` makes the `pull-request` step name `gh pr create --draft`. For a draft that team review
  opened (§6), `false` names `gh pr ready`, and `true` leaves it a draft. The check already accepts a draft.
- `pullRequest.titleRule`: the planner and builder briefs end with `Title rule: <text>`. So do the `minimal` and
  `pull-request` instructions. The rule applies to commit subjects and the pull request title.
- `branch.nameRule`: the core reads and validates it. Not built yet: how a run names a branch that it creates.
- `session.titleRule`: fills the label inside each root session title (§8). An explicit empty string turns title
  updates off.
- `questions.level`: the planner brief at `plan` and `questions` adds one sentence. Core-owned questions and the steps
  that signals schedule do not change.
  - `close-calls`: the planner asks only questions without a clear recommended answer. It records the other choices
    in the spec.
  - `every-choice`: the planner asks about each choice that the spec makes.
- `notify.waiting`: turns on notifications, below.
- `humanGates.level`: the level that a standing grant carries (§12, "Run grants"). On its own, it loosens no gate.

A text value is one line of at most 200 characters, with no control characters. For the other text rules, an empty
value clears the rule.

#### Session titles

- A missing `session.titleRule` uses `{label}`.
- `adlc-next settings set session.titleRule ""` writes the explicit opt-out.
- Other placeholders, including `{step}`, refuse `setting-value`.
- `{request}` is the scrubbed first line of the request, without backticks.
- `{label}` uses the first `#N` or GitHub issue URL in the request, shown as `#N`. It adds the ticket title when
  known. Otherwise, `{label}` uses about six scrubbed words from the request.

| State | Title |
|---|---|
| Running | `#123 · build · Scoped review reruns` |
| Waiting for the owner | Starts with `⏳`, for example `⏳ #123 · plan approval · Scoped review reruns` |
| Pull request completed | `#123 · PR #470 · certified`, or ends with `· not certified` |
| Hold recorded | `#123 · certified` or `#123 · not certified`, without a pull request |
| No pull request record otherwise | `finished` |
| Stopped | `#123 · stopped` |

The title reports the close result of the core for the current commit. The gate's verdict on the pull request is
the authority.

Titles fit 80 characters. The core shortens the label with `…`, never the state.

#### Notifications

With `notify.waiting` on, in a real run, the core sends one notification for each of these events:

- The run starts waiting for its owner or an engineer: a planning or intent question, plan approval, team review or
  a handover.
- The run finishes.

The core does not repeat a notification while the same questions stay open. A stop sends no notification.

- The title is `adlc-next: <repository folder name>`.
- The text is the ticket title, then `waits for <what>` or `finished`. Before the plan, the request's first line
  replaces the ticket title. The core shortens the text like `sessionTitle`.
- A notification never includes question text, code, paths or command output.

The core delivers a notification in the first way that applies:

1. When the adapter reports `notifications` (§8), the reply carries `notification: {title, text}` for the harness
   to show.
2. When `ADLC_NEXT_NOTIFIER` is set, the core runs it with the title and text as two arguments, and no shell.
3. On macOS, the core runs `osascript` with the same two arguments.
4. Elsewhere, the core sends nothing.

A notifier gets five seconds. Its failure never fails the operation. The log records a `notified` event with the
moment and whether the core sent it. State keeps the last notified moment.

#### Settings errors

The core refuses `settings-invalid`, naming the file and the key to fix, for:

- an unreadable file;
- invalid JSON;
- a duplicate key at the top level or in a touched section;
- a non-object;
- a non-boolean `pullRequest.hold`;
- an invalid `worktree.mode`;
- an invalid `owner.away`.

| Case | Refusal | The refusal names |
|---|---|---|
| Setting an unknown key | `setting-unknown` | The known keys |
| An invalid value | `setting-value` | The allowed values |
| A locked key | `setting-locked` | The level, the policy file and who to ask |

A missing policy file gives an error that names `.adlc/config.json`. It tells the owner to create the file or
remove `policy`. A symlinked policy file or a real path outside the repository refuses.

These errors do not block runs.

#### Writing personal settings

`settings set` accepts a value or an option label, ignoring case.

- It creates missing folders.
- It writes a temporary file in the same folder atomically, syncs it, then renames it.
- It keeps existing permissions, and unknown keys in their original order.
- Untouched member values keep their bytes. The touched section may be reformatted.
- A choice equal to the effective value still writes the personal choice.
- Only an equal value already in the personal file reports `unchanged` and writes nothing.
- When the personal file is a symlink to a regular file, the core writes the resolved target atomically, in the
  folder of the target.
- A dangling or non-file target refuses with a recovery action.
- After the rename, the core syncs the settings folder on Unix, best effort.
- A failed write removes the temporary file.
- An empty `ADLC_NEXT_SETTINGS` refuses writes and tells the owner to unset it.

#### Finding the policy

The repository's `.adlc/config.json` names the policy file with `policy`. The gate reads that setting from the
protected base branch, never from the change under review. So a change cannot point its own gate at a weaker policy.

A repository that drops the setting has no organisation lock. Code-owner review of `.adlc/config.json` guards
against that. Personal settings cannot name a policy.

#### Rule pack locks and nested configs

The organisation can lock rule packs on (§11.2). A folder of the repository can add rule packs for its own files. No
config can turn off a pack that the organisation locks.

The policy file may hold `packs`:

```json
{"packs": {"lock": ["accessibility", "storybook"]}}
```

| Key | Content |
|---|---|
| `lock` | Required. A list of built-in rule pack ids, each once. Each pack must be active in every run. |

- `packs` in the policy file holds only `lock`. An unknown key, an unknown pack id, a repeat and a wrong shape refuse
  `config`. The refusal names the policy file and the key.
- An external pack id is not a built-in pack id, so a lock on it refuses.
- A run reads the policy file from the run base, with the rest of `packs` (§12, "Reading the config of the run base").
  The core finds the file as the gate does ("Finding the policy").
- A policy path that is not a plain path inside the repository refuses `config`. So do a symlinked policy file and a
  file under a symlinked folder.
- A policy file that the run base lacks gives no locks, as a config without `policy` does. The gate refuses a missing
  policy file ("Finding the policy").

A **locked pack** is a pack that the policy names in `packs.lock`.

- A root `.adlc/config.json` that leaves a locked pack out of the active packs refuses `config`. A config without
  `packs` uses the recommended set, so a lock on an opt-in pack needs `packs.use` to name it.
- The refusal names the pack and the policy file. Its next action is to add the pack to `packs.use`, or to ask the
  policy owner to change `packs.lock`.
- A root `.adlc/config.json` whose `packs.off` names a rule of a locked pack refuses `config`. The refusal names the
  rule and the policy file. A lock keeps every rule of the pack on.
- No key of a repository or nested config lifts a lock.
- The core checks locks before the limits of this version (§11.2, "Choosing rule packs").

A **nested config** is a `.adlc/config.json` in a folder other than the repository root, such as
`web/.adlc/config.json`. It adds external packs for the files under its folder:

```json
{"packs": {"external": [{"id": "web-names", "path": "tools/names", "paths": ["src/**"]}]}}
```

- A nested config holds only `packs`, and `packs` holds only `external`. The entries are as in §11.2, "External rule
  packs".
- `path` and `paths` are relative to the folder of the nested config. The core puts the folder and `/` in front of
  each. So the example pack folder is `web/tools/names`, and the pack applies to `web/src/**`. The default `paths` is
  the whole folder.
- A nested `packs.use` or `packs.off` refuses `config`. Only the root config and the policy file choose packs and turn
  them off.
- Any other key, an invalid entry and invalid JSON refuse `config`. The refusal names the nested file.
- An external pack id appears once across the root config and every nested config.
- The core reads every nested config from the run base, never from the branch or the working tree.
- A symlinked `.adlc` folder or a symlinked `.adlc/config.json` below the root refuses `config`.
- A run base holds at most 32 nested configs. More refuse `config`.

A nested pack is an external pack in every other way. The core reads and checks it as a whole, names it in the closing
statement and gives its prose to roles. A required nested pack that is refused refuses the run.

Not built yet:

- The pull request gate does not check locks. It relies on the run.
- `start` and `done` do not check locks or nested configs in the working tree.

The cases are in [`pack-policy.jsonl`](../conformance/vectors/packs/pack-policy.jsonl). The checks are in
[`rule_packs.rs`](../crates/adlc-packs/src/rule_packs.rs) and the reader of the run base is in
[`external.rs`](../crates/adlc-review/src/external.rs).

#### Defaults

- Gate mode is `warn`.
- The consent guard is off.
- There is no allowed-models list.
- There is no spend limit.
- `worktree.mode` is `reuse`.
- The core does not merge.

#### Signing

Signing defaults to `git`. It uses the owner's normal GPG or SSH git signing configuration, without overriding it.

When `.adlc/config.json` cannot be parsed as JSON:

- `adlc-next approve`, the run's closing statement and the approval check treat signing as `git` mode. They warn on
  stderr, naming the file and the parse error.
- `verify` refuses the unparsable file rather than falling back.
- The full gate reads the config of the protected base branch.

A file that parses with an invalid `signing` section is refused.

#### Models

The core names roles: `planner`, `builder`, `reviewer.<id>`, `verifier`, `fixer`, `second-opinion`, `premortem`,
`approver` and `judge`.

- A role points to a strength (`cheap`, `mid`, `frontier`) or to a model.
- A role object has `strength` or `model`, an optional `effort` and an optional `fallback`.
- `fallback` is `false`, `true` or a model id. Only `reviewer`, `reviewer.<id>` and `second-opinion` with a strength
  take it. The core refuses it on a pinned role and on any other role. §7.4 gives its effect.
- The policy maps each strength to a model per provider. It may set an effort level.
- `models.virtualFamilies` lists model id prefixes for gateway aliases. Each entry is a nonempty string without `/`,
  white space or control characters. A model under a listed prefix is its own family, named by its full id (§7.4). So
  two aliases are two families, and one alias is one family. A prefix that no model uses is allowed.
- `init` writes `"virtualFamilies": []`. The built-in setting is an empty list.
- Each step that only reads a packet can run through a provider or through the harness. A provider runs it in
  parallel and the core counts its cost. The harness lets plan credits be used.

The built-in model settings equal the settings that `init` writes. Both use one shared default list. That list is
checked offline against the saved gateway catalogue.

The eval-only `eval-owner` is not a configurable role. Its model and brief come only from the process-start eval
config (§7.5). No repository strength or effort override applies to it.
## 13. A run's state

#### Where run state lives

- The core keeps run state under the git directory that all worktrees share:
  `adlc-next/runs/<ticket id>/state.json` and `log.jsonl`.
- `remote.json` in the same folder lists each remote decision ref that the core checked, with its outcome (§7.2,
  "Remote decisions").
- `remote-questions.json` in the same folder holds the generation of each open handover question that a remote
  answer can answer (§7.2, "Remote decisions").
- `remote-update.json` in the same folder holds the `issued` time of the last update-core decision that the run
  applied (§7.2, "Remote decisions").
- The log holds every request and its answer.
  - This includes a request that the core refuses after it finds the run and before it saves the state. The core
    logs that refusal and does not save the state.
  - If the core cannot write that log line, the refusal says so and names the next action.
  - A request refused before the core finds a run has no run log to go to.
  - One refusal changes no file, the log included: a late answer that cannot replace an away answer because the run
    started before away answers kept their questions.
- Not built yet: a push copies the run state to `refs/adlc/runs/<ticket id>`.
- A new session resumes a run with `/adlc-next` and no other text.
- Heavy steps take a machine-wide lock. Heavy steps are the core checks of `test-first`, `base-proof`, `build` and
  `mutation`: builds, test suites and mutation. The lock is a file in the system temporary folder.
  - The lock is per user. The file names carry the user id, so users of one host do not share a lock. The core opens
    the lock file and the holder note without following a link, creates them with mode 0600, and refuses a file that
    another user owns.
  - A `done` tries the lock once before the step's check starts. A free lock is held for the whole check.
  - With a busy lock, the check runs with command starts closed. A check that starts no command answers without a
    wait.
  - When the check tries to start a command, the core waits for the lock and then runs the check again from the
    start. The second run gets a full step budget, so the wait does not count against it.
  - A `build` that re-freezes its tests waits for the lock before the re-freeze.
  - A waiting run says what it waits for in its work frame (§7.3). The text names the holder's run and step when the
    holder recorded them and the holder's process still runs.
  - The holder note has the holder text on its first line. Its second line holds the process id and start time of the
    holding core. A note whose process has ended, or that has no second line, names no holder: a killed core left it.
    The wait text then says "Another run".
  - The wait does not count as `check` time. The log and `status` report it apart (§7.2 timing, "Timing in the log"),
    and the dashboard shows it while it lasts (§7.1).
  - A wait stops after 30 minutes. The `done` then refuses `machine-busy`. The refusal does not count as a try.
    Its next action is to let the other run's step finish and call `done` again.
  - The lock is best effort. When the core cannot open or take the lock file, it prints a warning and runs the
    check without the lock. `doctor` prints a `machine-lock: warning` line when it cannot open the lock files.
  - The lock is released when the check ends, before a judge reads the diff.
  - Every command that the core starts gets the environment variable `ADLC_NEXT_MACHINE_LOCK=held`. A core that
    starts with this value takes no machine-wide lock: it runs inside the check of the core that holds it. So a test
    that drives `adlc-next` itself does not wait for the lock of the core that runs the test. The pinning test is
    `a_serve_driven_check_does_not_deadlock_on_the_machine_lock` in
    [`build_steps.rs`](../crates/adlc-core/tests/build_steps.rs).

#### The run's writer

Each save of `state.json` records the core build that wrote it, in `writer`:

- `version`: the core version, such as `0.1.0-alpha.6`.
- `build`: the build identity. It is the version plus the build commit (`+commit.<sha>`), or plus a fingerprint of the
  binary (`+binary.<hash>`) when the build has no commit. The mutation cache key uses the same identity
  ([`binary_version`](../crates/adlc-packs/src/lib.rs)).
- `commitTime`: the build commit time in Unix seconds. Only a branch build has it.

Before the core uses a run for a request, it compares `writer` with its own build
([`writer.rs`](../crates/adlc-core/src/writer.rs)):

| `writer` | Result |
|---|---|
| Missing: the state is from a core before the field existed | Accepted |
| A lower or equal version, by semantic version precedence | Accepted |
| The same version, both with a `commitTime`, and a later one | `core-too-old` |
| A higher version | `core-too-old` |
| Not an object with string `version` and `build`, and an optional whole `commitTime` | `state-unreadable` |

- A version that is not a semantic version cannot be ordered and is accepted.
- The `core-too-old` next action is `Update adlc-next to ≥ X`. X is the writer's version, or its build when the
  versions are equal.
- The core makes this check before the step table check. So an older core never moves a newer core's run to its own
  step table.
- A save does not replace a `state.json` whose writer is newer. It fails with the same text.
- A save that would change only `writer` leaves `state.json` as it is. So the rollback of a refused request changes no
  file, whichever build of the same version wrote the run last.
- The conformance checks are `each_save_records_the_core_version_and_build_contract` and
  `a_core_older_than_the_run_writer_refuses_contract` in
  [`run_writer.rs`](../crates/adlc-core/tests/run_writer.rs).

#### Check command groups

A check command can outlive a core that is killed. The core records each command's process group, so a later
request can end it.

- Each command that a check starts runs in its own process group. On Linux, the command also gets `SIGKILL` when
  the core thread that started it ends.
- On Unix, a watchdog joins each group. The watchdog is a `/bin/sh` that reads a pipe from the core.
  - When the command ends under the core's control, the core writes one line and the watchdog exits. It ends no
    process.
  - When the pipe reaches end of file first, the core has ended. The watchdog sends `SIGKILL` to the whole group,
    itself included.
  - If the watchdog cannot start, the core ends the command's group and the command fails to start.
  - While the watchdog lives, no other process can take the group id.
- A process that calls `setsid` or `setpgid` leaves the group. No watchdog, record or later request ends it.
- During a `done`, the core writes one record for each started group to `check-groups/<pid>.json` in the run's
  state folder. The record holds `pgid`, `token`, `started` (Unix milliseconds), `core` (the core's process id) and
  `coreStart` (the core's start time, or null where the core cannot read it).
- Each command of the group has the token in `ADLC_NEXT_CHECK_GROUP`. The core removes the record when the command
  ends.
- A `done` of an open run, and the save of a stopped run, end each recorded group that is still alive. Then the core
  removes the record. The `done` does this before its check.
- A `status` does the same for the run it reads, whatever the run's state. An older core does not know the records, so
  a killed newer core can leave one after the older core ends the run.
- The core ends a group only when it can show that the group is the recorded one. Otherwise it removes the record
  and ends no process.
  - On Linux and other Unix systems, a living member of the group must have the recorded token.
  - On Windows, the recorded process must still run and must have started within 5 seconds of `started`. The core
    then ends its process tree.
  - A record whose core still runs stays. That core ends its own groups.
- These tests pin the rules: [`process_groups.rs`](../crates/adlc-packs/tests/process_groups.rs) and
  `done_and_stop_end_a_check_group_that_a_killed_core_left` and `status_clears_a_check_group_record_of_a_dead_core` in
  [`engine.rs`](../crates/adlc-core/src/engine.rs). `a_note_of_a_dead_or_unrecorded_process_names_no_holder` in
  [`machine_lock.rs`](../crates/adlc-core/src/machine_lock.rs) pins the holder note.

#### Step table

A step table is the ordered list of steps that a binary runs. A release binary has one step table, `builtin`. A test
build can select a fixture step table with `ADLC_NEXT_STEP_TABLE`. A release build refuses a fixture step table name.

- At `start`, the core writes `step-table.json` to the run's state folder. It holds three fields:
  - `name`: the step table name.
  - `steps`: the step ids in order.
  - `binds`: for each step id, a text that names the evidence a pass of that step binds.
- An example: `{"name":"builtin","steps":["plan",…],"binds":{"plan":"ticket.json and spec.md under the plan rules",…}}`.
- Each binary declares the `binds` texts in [`steps.rs`](../crates/adlc-core/src/steps.rs) (`binds`). A step changes
  its text when it starts to bind other evidence, or the same evidence with another meaning.
- Before the core uses a run for a request, it compares `step-table.json` with the binary's own step table as JSON
  values. Key order and spaces do not count.

| `step-table.json` | Result |
|---|---|
| The same `name`, `steps` and `binds` | Accepted |
| The same `name` and `steps`, and no `binds` | Accepted |
| The same `name`, other `steps` or `binds`, and the run can move (see below) | Accepted after the move |
| Missing | `table-unknown` |
| Unreadable, or not JSON | `state-unreadable` |
| Another `name`, no `name`, other `steps` or `binds` that cannot move, or an extra field | `table-mismatch` |

#### Moving a run to a newer step table

A newer binary can carry an open run to its own step table. The core moves a run only when it can prove that each
passed step keeps its meaning. A passed step is a step of the run before its open step, `open` in `state.json`.

The core moves the run when all of these are true:

- `step-table.json` has exactly `name`, `steps` and `binds`, and `name` is the binary's step table name.
- `binds` has one text for each saved step id, and no other entry.
- `state.json` is readable and has `open`.
- The core can read the run's step ids: `signals.json` for a signal-driven table, else the saved `steps`.
- Each step that the run passed or has open is in the saved `steps`. The saved `steps`, up to the last of these
  steps, are the first steps of the binary's step table, in the same order.
- Each passed step has the same `binds` text in the saved table and in the binary's step table.

So a newer binary may add, remove or change steps after the open step. It may also change what the open step binds.

- To move the run, the core first appends a `step-table-carried` event to the run log. The event holds `ts`, `from`
  (the saved table) and `to` (the binary's table). Then the core replaces `step-table.json` with the binary's table.
- If the core cannot write the log or the file, it refuses `table-mismatch` and asks for a writable run folder.
- A `step-table.json` without `binds` comes from a binary that did not name what its steps bind. The core cannot
  prove a move for it, so it refuses as before. So a run started by such a binary still refuses after an upgrade that
  changes its steps. The owner stops and restarts that run once. Runs that later binaries start can move.
- The log event comes before the file. `step-table.json` is replaced in one rename. So a crash leaves the old table
  or the new one, never a mix. After a crash between the two writes, the next request moves the run again.
- Anything that the core cannot read or prove refuses with `table-mismatch`. It never guesses a step's meaning.

When the saved table has the binary's `name` and a step up to the open step changed, the refusal message names those
steps. A changed step is a passed step with another `binds` text or no place in the binary's table, or a step whose
place up to the open step differs.

- So a binary whose `builtin` steps differ, and that cannot move the run, refuses it. The next action names the
  binary with the run's original steps, or a stop and an archive of the run.
- [`step-table.jsonl`](../conformance/vectors/run-state/step-table.jsonl) holds the cases. The `open` field of a case
  is the run's open step; a case without it has no `state.json`.

#### Eval runs and stopped runs

- Only eval runs store `eval: true`, `interventions` and `eval.json` (§7.5). These three are eval-only.
- Open and finished real runs omit `eval` and `stopped`.
- A stopped run, real or eval, stores `stopped: {by, moment, policy, question, reason}` and clears its questions.
  Real and eval runs share this stop record.
- A real stop uses `by: owner`. A stop by an eval policy uses `by: eval`.
- When a person answers a stop question, the core records a reason that names that moment. The answer `stop` alone
  is not enough.
- The mode is immutable. It must agree with the process, the eval record and every existing statement.
- A real process inspects only the chain tip for the eval mark. Append checks and normal evidence checks still refuse
  mixed chains.

#### Questions and answers

- `asked` in `state.json` maps each planning question id to the Unix milliseconds when the core first asked it.
- Each answer holds `by` and `at`.
  - `by` is `owner`, `away`, `eval`, `express` or `policy`. Older state without `by` defaults to `owner`.
  - `at` is in Unix milliseconds.
- An answer may also have `reply`: the owner's own words, when they differ from the recorded answer. A number that
  picked an option keeps the submitted words when the agent sent no `reply`. Older state without `reply` stays
  readable.
- `planning_questions` keeps each original planner question. This includes the options that the core checks for a
  late answer.
- `refusedReplies`, `stoppedAt` and `stoppedStep` feed the decision record (§7.2, "The decision record"). Older state
  without them stays readable.
- `decisionRecord` names the commit and the `sha256` digest of the decision record that the core last wrote (§7.2,
  "The decision record"). Older state without it stays readable.

The log records these answer events:

| Event | Fields |
|---|---|
| `away-answer` | `ts`, `question`, `answer` and `setting` |
| `away-answer-replaced` | The time, the question and the replacement answer |
| `eval-answer` | `ts`, `moment`, `policy`, `question` and `answer`. An eval approval adds `commit` and `planCommit`. An eval waiver adds `waiver`, its commit |
| `not-run-waived` | `ts`, `by` (`person`), `source` (`terminal`), `step`, `waived` (the digest of the waived statement) and `commit` |
| `eval-stop` | `ts` and the terminal `stopped` record (§7.5) |
| `eval-question-denied` | `ts`. It does not record the prompt text (§7.5) |

- The three `eval-*` events include `interventions`.
  - For answers and stops, `interventions` is keyed by moment and policy.
  - For tool denials, it is keyed by `harness-question` and `deny`.
- `owner-model` answers also record `cause`. `cause` is null on success.
- A fallback stop names the cause in `stopped.reason`.

#### Existing work

For an existing-work run, `state.json` stores `existingWork`.

- Before the first `done` of `plan`, `existingWork` holds only the local binding and the commit list. That `done`
  adds the owner and the intent.
- State also keeps the starting `tree`. The core does not copy `tree` to the ticket or to existing-work evidence.
- `intent.txt` holds the capped, quoted source text (§7.2).
- `base-proof.json` holds structured proof evidence, not output.

Before it returns a packet, the core refuses with `signals-state` when:

- `state.json` and the saved signals disagree on existing work.
- The checked chain claims existing work, but state does not.

A new run does not need statements yet. Full `done` checks also verify the signal digests and the base.

#### Dashboard

The dashboard snapshot is a view of `state.json` and of counted `log.jsonl` timestamps. The core does not store it.

The dashboard counts these entries:

- The requests `start`, `next`, `done`, `answer`, `turn-ended` and `stop`. Refused calls of these verbs count too.
- Event lines and certificate lines.

It does not count `status`, `why` or tool polling. It ignores incomplete or malformed log lines.

| Field | Value |
|---|---|
| `started` | The first counted timestamp |
| `lastEvent` | The latest counted timestamp |
| `stepSince` | The first accepted packet that names the current step after a change. Repeated packets do not reset it |

- An unknown timestamp counts as zero. A future event has age zero.
- A missing or unreadable saved schedule shows no steps. It never changes whether a run is guarded or may advance.

Derive the state of a row in this order:

1. A stopped run has no row. A finished run is `done`.
   - `finished` is the first counted entry that meets one of these conditions:
     - Its reply says `finished:true` or `status:finished`.
     - It is an accepted packet with `step:null` and a completed `position:[n,n]`.
   - Older logs without that marker use their first counted timestamp. That is zero when unknown.
   - Later requests never move the finish time.
2. An open run with a `handover-*` question is `failed`. There is no failed run status.
   - An unreadable `state.json` also gives a failed row. The row has request `(state unreadable)`, no branch, no
     session and unknown timestamps.
3. An open run that waits for `owner` or `engineer` is `waiting`.
   - `waitingSince` is the first counted entry after the last accepted answer whose reply lists a still-open
     question.
   - Without such a reply, `waitingSince` is the timestamp of that accepted answer. With no accepted answer, it is
     the first counted timestamp.
   - This fixed fallback also covers questions that a refused call saved without returning a question packet.
   - Later refusals never move `waitingSince`.
   - An unanswered wait never ages into `stalled` or `abandoned`.
   - Only derived `waiting` rows have a non-null `waitingSince`.
4. A run that waits for `agent` or `ci` becomes `stalled` after 30 minutes without an event. It becomes `abandoned`
   after 7 days without an event.
5. Otherwise, a run is `working` before 5 minutes without an event. It is `idle` from 5 minutes without an event.

Not built yet: states that come from server data.

A new event clears `stalled`. An answer clears `waiting`.

Without `--all`, the dashboard hides these rows:

- `done` rows, 24 hours after their fixed finish time. It counts them in `hidden.done`.
- `abandoned` rows. It counts them in `hidden.abandoned`.

The dashboard hides a `failed` row when its run is stopped. It also hides the row when a newer run id exists on the
same repository and branch. This holds even when that newer run has since stopped.

The dashboard skips stopped runs before it opens their logs. Without `--all`, it also skips the log of a finished
run whose `state.json` modification time is at least 24 hours old. It counts that run directly in `hidden.done`.
`--all` reads those finished logs.

The dashboard orders the groups as in this table, from top to bottom:

| Group | Sort order inside the group |
|---|---|
| `waiting` | `waitingSince` ascending |
| `stalled` and `failed` | `lastEvent` ascending |
| `working` and `idle` | `lastEvent` descending |
| `done` | Finish time descending |
| `abandoned` | `lastEvent` ascending |

- Ties break by run id, then by shared git folder.
- A snapshot has no previous order.
- For later refreshes, the pure ordering function accepts state-qualified row keys:
  - Unchanged rows keep their relative order.
  - New or changed rows enter by their sort key.
  - A state change invalidates a saved position, even within the same group.

#### Review state

`review.json` adds the phase `answering`, with no new fields.

- The first reviewer without a passed result is current.
- Each `<state dir>/review-packet-<id>.txt` holds the full prepared instructions, the response schema and the
  scrubbed change packet.
- The core size-checks every packet before it writes any packet file.

Answers:

- Answers are flat files at `.adlc/changes/<run>/review-r<round>-<id>.json`. Only the current answer is in
  `mayWrite`.
- Until every reviewer answers, `to` stays the packet tree. Only the answers of this round may differ from it.
- A refused answer leaves the saved review state unchanged.
- The cap for an answer file is 64 KiB.
- The core refuses raw or decoded finding text that the secret scrubber or the diff-copy scrubber would change. It
  does not normalize the text silently while the branch keeps the unsafe original.
- The core refuses duplicate fields. It validates the original JSON against the strict findings schema.
- When the last answer arrives, the core re-parses every answer from the final tree before it accepts the round.
- When all answers pass validation, the reviewed tree includes the answers and the normal loop resumes.
- In `verifying` and `fixing`, the run's `.adlc/changes/<run>/review-r*-*.json` answer files are frozen. This
  includes earlier rounds.

Reviewer models:

- `review-model-r<round>-<id>.json` in the state folder records the mapped gateway model of each issued reviewer
  dispatch. It holds `null` when the model was unmapped.
- A missing record also means an unknown model and no family independence. It must not silently become the
  configured other-family model.
- A mapped model is compared by the family rule of §7.4.

#### Team plan review

`plan-review.json` (`adlc.plan-review/1`) in the run's state folder holds the team review of the current covered plan.
It has these fields:

- `digest`, `commit`, `number`, `url` and `reviewers`.
- `state`: `waiting`, `approved`, `skipped` or `failed`.
- `openedAt` and `checkedAt`.
- `approvedBy` or `error`, when known.

A new covered digest replaces the file. The log adds these events:

- `plan-review-opened`.
- `plan-review-approved`, with the login and the commit.
- `plan-review-skipped`.
- `plan-review-failed`.

Answers keep `by: express` for an express approval (§6). `plan-review.json` is run state, not a statement. The gate
does not read it.

#### Harness report, sessions and builder

- `state.json` stores the latest adapter `harness` report. Older state without it loads as no report.
- On `next`, a valid report replaces the stored report before the core builds the packet. An invalid report changes
  no run state.
- `sessions` holds the holders and their known ancestors. The core records them at start or at adoption.
  - Older state without `sessions` counts `session` alone.
  - At lookup, the recorded ancestors of every member count too.
  - A parent walk stops at 32 links or at a repeated session.
- `adoption-policy.json` in the run state folder holds blocked sessions, their prior members, grants and a revision (§8).
  A separate `adoption-policy.lock` serializes its updates. `adoption-sessions` keeps a hash-named record for each
  session named by the policy. The records must match the policy. A missing policy has no blocks or grants only when
  those records are absent. A damaged or unreadable policy refuses adoption and cannot hide a recorded session from
  the guard.
- `tool-before` does not save run state.
- `root_session` is the title owner. The core sets it at start. On `next`, the core moves it when the call comes from
  outside the run's session tree. Adopting a child does not change it.
- The `session-adopted` event records `from`, `to`, `role` and `step`.
  - `role` and `step` describe the open dispatch before the adopting call.
  - They are `null` when unknown.
- `builder` is the session that adopted the run as a direct child of the previous holder. The adoption came through
  `next`, `done` or `answer` while `test-first`, `build`, `static-checks` or `mutation` was open.
  - A builder that is already named keeps its naming step. Its children and descendants do not replace it.
  - `builderStep` records the step where the core named the builder.
  - Both fields are optional. Older state has neither.
  - A passing `review` or `second-opinion` step clears both fields. The builder returned before that step, so no
    builder serves the steps that review reopens until the core names a new one.

#### Pull request

`pull-request.json` (`adlc.pull-request/1`) records `number`, `url`, `headRef` and `headSha` after the pull-request
check passes. The log adds a `pull-request` event with the number and the URL. The core appends the log line before it
writes the file, so a file on disk always has its log line. This file is run state. It is not a
statement and not a merge authorization.

#### Timing in the log

Each request line also has `ms`: the core's time from receipt to the log write. For a terminal stop, `ms` starts after
the person confirms.

A `done` line has these fields:

- `phases`: phase names with milliseconds. A phase that did not run is absent. The phases are `lock`,
  `machine-wait`, `clean-before`, `check`, `clean-after`, `statement`, `signals`, `publish`, `certificate` and
  `packet`.
  - `lock` is the per-run state lock. `machine-wait` is the wait for the machine-wide lock of heavy steps (§13).
  - A phase that contains a machine wait does not count it. `check` holds the check, not the wait.
- `commands`: one `{step, id, kind, ms, exit}` for each command that its check started or refused.
  - `commands` holds at most 1000 entries. Above that, the line has `commandsDropped`.
  - `kind` is `test`, `check`, `static`, `format`, `baseline`, `mutant`, `syntax` or `other`.
  - `exit` is a code, `"signal"`, `"timeout"` or `"not-run"`.

A refused line has `cause`, a stable short id. It has `causes` when there are several. The reply does not carry them.

- [`timing.rs`](../crates/adlc-core/src/timing.rs) lists the causes.
- Adding a cause is additive. Renaming a cause is a contract change.
- Readers ignore fields that they do not know.
- A field that is missing from an older line is unknown, not zero.
- The core never copies command text into these fields.

These tests pin the timing rules:

- [`lifecycle.rs`](../crates/adlc-core/tests/lifecycle.rs): `every_logged_request_has_ms`,
  `done_line_has_phases_and_commands`, `refusal_cause_is_logged_and_the_reply_is_unchanged` and
  `status_reports_step_timing_and_old_logs_are_unknown` pin the log additions.
- [`command.rs`](../crates/adlc-packs/tests/command.rs): `recording_lists_each_command_with_kind_id_ms_and_exit`,
  `refused_command_is_recorded_as_not_run_with_cause` and `commands_outside_a_recording_are_not_kept` pin command
  recording.
- [`steps.rs`](../crates/adlc-packs/tests/steps.rs): `build_records_the_test_and_each_check` and
  `failed_check_and_failed_test_note_both_causes` pin command kinds and causes.
- [`command_runner_tests.rs`](../crates/adlc-packs/src/mutation/command_runner_tests.rs):
  `mutation_records_baseline_mutant_and_syntax_kinds` pins command kinds and causes.
- [`commit_plan_files.rs`](../crates/adlc-core/tests/commit_plan_files.rs):
  `run_field_rewrite_refusal_has_cause_run_fields_updated` pins the run-field refusal.
- [`dashboard.rs`](../crates/adlc-core/tests/dashboard.rs): `timing_fields_do_not_change_the_snapshot` pins reader
  compatibility.

#### Stops in the log

A confirmed terminal stop appends this line, with the stop reply from §7.1:
`{"ts":…, "request":{"op":"stop","session":"cli","run":"T-…","source":"terminal"}, "reply":{…}}`

- A cancelled or refused stop leaves state and log unchanged.
- A page-confirmed stop records the answering session and `source: chat`. A relayed stop records
  `source: agent-relayed` and the scrubbed, capped `words`.
- A team-review skip records its covered digest and the corresponding source and, for a relay, the words.
- A confirmed change to frozen tests records its stage, `unlock` or `accept`, and the chat source.

#### Frozen and built state

- Build checks and static checks take the frozen tests and config from the subject commit of the last passing
  `test-first` or `base-proof` statement. A re-freeze at build (§6) adds a later `test-first` statement.
- They take the built tree from the last passing `build` statement, or from a fresh checked minimal run.
- When `test-first` or `base-proof` is scheduled, it needs a passing statement before build or static checks.

`frozen.json` and `built.json` are caches, not authority:

- Dropping a frozen path or replacing its hash refuses the check.
- Replacing a build cache cannot skip build checks for a different tree.
- `static-overlap.json` is a cache of the same kind. A kept pass can skip a static command only for the same files
  and config (§11.1, "Static checks beside build's tests").

`check-outputs.jsonl` lists the check outputs that the core removed (§11.1, "Check outputs"). It is a record for
people, not statement evidence, and no check reads it.

Local run files and the local statement chain are not authentication. Check code can forge them together. Only the
gate decides.

#### Ticket seal

`ticket-seal.json` (`adlc.ticket-seal/1`) records the relative `path`, the whole-file `sha256`, the `frozen` flag and
the last core-owned `runFields`.

- Owner-answer recording and draft acceptance keep that core-owned baseline. Only a core run-field update replaces it.
- An update with equal values keeps the ticket bytes and still records `runFields`.
- The core enforces the digest before every non-planning check, not only after the freeze.
- Once the ticket is frozen, the seal must also agree with the ticket entry in `frozen.json`.

`ticket-sealed.json` holds the exact last sealed ticket bytes.

- The core replaces it atomically before it updates `ticket-seal.json`.
- It is a restore copy only when its digest matches that seal.
- A missing or torn copy requires restoring run state or starting a new run.
- The core rewrites neither file after the freeze boundary.

`ticket-lock.json` records, independently, that the ticket crossed the freeze boundary.

- After the boundary, missing or inconsistent seal state refuses the check. The next action is to restore run state
  or start a new run.
- Deleting both `frozen.json` and `ticket-seal.json` cannot create a new unfrozen seal.
- Before the boundary, an authorized planning step may initialize a seal.
- Before the boundary, a non-planning step with an unsealed ticket must first finish planning and approval.
- After the boundary, no core write and no planner write may re-seal the ticket.

`current-approval.json` records the approval request and its phase.

- Its change phase lets the dispatched planner write the draft. This lasts until the next approval request or a
  person's approval, and only while the ticket is not frozen.
- Ordinary approval waiting does not let the planner write the draft.

#### Signal digests

- `state.json` holds `signals_sha256` and `previous_signals_sha256`.
- Before the core replaces `signals.json`, it saves the new digest and the digest of the previous file. It does not
  save unfinished workflow progress with them.
- During recovery, the core accepts either digest.
- A refused operation may roll back workflow progress, but not this digest transition. This keeps the run resumable
  across a refusal, or across a crash on either side of the signals-file rename.
- The unkeyed digest detects edits to `signals.json` alone.
- The path rules guard `state.json`. They are not a sandbox.
- The validated statement chain independently keeps supported pending mutation and review checks scheduled. This
  holds even when someone edits both files and their digest.
- Pack checks derive `tests_required` from the checked run signals and that chain.

A run that started before signal digests existed must be restarted.

- A missing digest refuses `done`. Its next action asks the owner to archive the old run folder and start a new run.
- Optional legacy base metadata stays readable only when the run has a digest. It is not a migration path for runs
  without one.

## 14. Lesson records

Not built yet: lesson records. The core will write them at the end of a run, with no extra model call.

```json
{ "schema": "adlc.lesson/1", "ticket": "T-…", "kind": "finding-confirmed", "category": "state-and-races",
  "reviewer": "correctness", "severity": "medium", "where": { "path": "src/x.ts", "line": 42 },
  "text": "…", "evidence": "sha256:…" }
```

`kind` is one of these values:

- `finding-confirmed`.
- `finding-dismissed`.
- `correction`: an answer was misread, or a plan was sent back.
- `unsure-signal`.
- `process`: a stalled run, a limit reached, or a step that found nothing.

The core only writes these records. Grouping and reporting happen outside the core.

## 15. Versions and tests

- Every file and statement carries a `schema` with a major version. The core reads the current major and the
  previous major.
- A change to this contract comes with the matching change to the conformance suite, in the same pull request.
- Each section maps to a test layer:

| Section | Layer |
|---|---|
| Signals, path rules, secret scrub, statement checks | Rule vectors |
| Steps, refusals, `done` rules, resume | Lifecycle scenarios with a scripted stand-in for the model |
| Existing work | `existing-work/` rule vectors, plus core, pack and gate scenarios |
| Packs | Language-pack test repositories |
| Lint rules | Rule vectors |
| Adapter | Adapter conformance, with one scripted run per harness |
| The whole run | End-to-end tasks with real models, inside the turn budgets |

## 16. Not verified yet

These items are not verified yet:

- The patch-id binding of a certificate across a rebase, and across a merge of the base branch.
- The CI-only mirror, and the protection of refs.
- Pull requests from a fork.
- Signing a build in the real repository.
- Each harness other than OpenCode, with a real run.
- A reviewer that works from a packet, compared with a reviewer that has read access, on the review evals.
- The cost of always dispatching a planner and a builder.
- Whether an advisor check before approval catches wrong plans often enough to pay for itself.
