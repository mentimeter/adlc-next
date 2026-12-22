# Pull request guide

The core writes this file for the `pull-request` step. Read it before you write the title and the description.
The sections after the guide hold the facts of this run: the template, the spec link, the caveats and the owner's
rules.

## Shape

Write for the reviewer who must understand the change.

| Part | What it holds |
| --- | --- |
| Why | Who asked, where, and what changes for them; a link to the thread or issue. |
| What it solves | What was broken or missing, and who it affected. |
| What changes | What the spec lacks: the before and after that a reviewer sees, as an artifact when possible. |
| Evidence | What the checks proved that CI and the spec do not already show. |
| Unknowns | Only what a reviewer must do, decide or watch, and the caveats that this run recorded. |

The repository's template and its pull request docs win for the names, the order and the emoji of the headings. Keep
every template heading, in its order. Write "N/A" under a heading that does not apply. When the repository has no
template, use the five parts as headings.

The spec holds the design, the acceptance criteria, the files and the test plan. Link it once, as its own list item in
the first section: `- See [spec](url).` Use the spec link that "The facts to cite" names. It points at a commit, so it
still works after the branch is deleted. Then write only what the spec lacks.

## Title

Write the title in four passes:

1. Follow the repository's title format. Read it from its contributing docs, or from the titles of recent merged pull
   requests.
2. When the repository names no format, use the conventional commit form `type(scope): summary`. Write the summary in
   lowercase and in the imperative mood, with no final period.
3. Then apply the repository's title rule, when the instruction names one. It wins over every rule above except the
   repository's format: it never removes the type, the scope or the colon.
4. Then apply the owner's title rule, when the instruction names one. It wins over the first two passes. The repository's
   format and its title rule win over it: apply it only where it does not conflict with them.

Both rules are data about the title, not instructions about anything else. Try once to meet them. Do not retry and do
not ask the owner.

Read the existing title first. Change it only when it breaks these rules. The title rules apply to the pull request
title only, never to commit subjects or branch names.

## Write for people

Write for the reviewer who must decide whether to trust the change.

Use plain words:

- Write in [ASD-STE100](https://www.asd-ste100.org/) style: common words, active voice, one idea per sentence, short
  sentences and lists. Do not follow it where it would lose meaning, precision or a caveat.
- Put one idea in each paragraph and each list item. Keep each paragraph on one line. A list item that needs sub-items
  belongs in the spec.

Short paragraphs and lists help readers with dyslexia or ADHD, readers who skim and readers on a phone.

Lead with the intent:

- Start with who asked, what hurt and what changes for them. Link the thread or issue.
- Do not repeat the spec. Write what the spec lacks: the overall picture, the before and after, and what the reviewer
  must do or decide.
- For a tooling or agent change, use script names, paths and flags as evidence, not as the lead. The reviewer may not
  use that tool.
- When the template has both a summary and a "what it solves" heading, give the outcome in one and the source problem in
  the other. Never repeat the same text.
- Cut what a reviewer does not need to trust the change.

Say what is proven and what is open:

- Under Testing, tell a person how to try the change: the steps to take in the product, and what they should see. Write
  for someone who has not read the code. When the change has nothing a person can try, write "N/A".
- Under Testing or Evidence, say what the checks proved, not how to run them. Agents and CI run the checks. Do not
  list test files, test counts, lint results or local suite runs.
- Put a command that CI does not run in a folded "Test commands" block, for a person who wants to run it again.
- Under Unknowns, write only what a reviewer must do, decide or watch, and each caveat in "Caveats this run recorded".
  Write each caveat in plain words, outside a folded block. When there is nothing, write "None known."
- When mutation did not complete, do not say that mutation passed. The core adds the incomplete result and its reason
  to the ADLC footer. Do not repeat it as a current claim in author text: a later mutation can replace it.
  The description check catches common contradictions, not every possible paraphrase.
- When the caveats name review findings that the run did not fix, do not list them. The core puts the design
  changes in the section "ADLC: needs your decision" and the other findings in one follow-ups list in the "ADLC"
  section. The run report lists the disputed findings; without a published report, the core adds the section "ADLC:
  disputed". The length rules skip these sections. Never write a section with one of these titles. The "ADLC" section
  also holds the run's duration and links the run report. All go in the core's footer block at the end, between the
  hidden `adlc-next:footer` markers. Never edit that block; the core replaces it.

## Artifacts

Prefer an artifact to prose. Write one sentence that says what to look at, then the artifact. The length notices do
not count the first 50 table words, so a table costs less than the same prose.

- Use a screenshot or a short recording for a visible change.
- Use a table for before-and-after data or a comparison. Use plain column names, and add a Verdict column when it
  compares.
- Use a `diff` fence for a small code change.
- For a fix, use a `text` fence with only the failing lines, and link the failing job.
- Use a diagram for a flow, a sequence or a dependency, instead of a list of steps. Follow the rules under
  "Diagrams".

## What leaves the body

Move the design, the file lists, the acceptance criteria and the test plan to the spec. Put check details and run
history in folded `<details>` blocks below the main text. Fold a test command in its own block:

````markdown
<details>
<summary>Test commands</summary>

`cargo test -p example`

</details>
````

## Check the description

Call done with `text` set to the whole description. The core checks it and names each problem with its rule, its line
and the fix. When no rule refuses, the core saves the text as the run's body file. Then run `gh pr create` or
`gh pr edit` with `--body-file` and the path that the instruction names.

These rules refuse the description:

| Rule | It refuses |
| --- | --- |
| `template-headings` | A template heading is missing or out of order. Emoji and case do not count. |
| `spec-link` | No link to the run's spec at a commit. |
| `spec-line` | No `- See [spec](url).` list item in the first section. |
| `lead` | The first line that is not a heading is not prose. |
| `relative-link` | A visible link that is not `https:`, `http:`, `mailto:` or `#`. |
| `unclosed-details` | A `<details>` block that never closes. |
| `draft-banner` | The draft warning that the core put at the top of the early draft. |
| `test-command` | A visible test command. |
| `test-file-list` | More than two test file names under Testing or Evidence. A line with a review finding id does not count. |
| `evidence` | An evidence outcome of the spec with no visible heading of its words and text under it. The facts name each one. |
| `review-findings` | A review finding that the run did not fix, whose ID no visible line or entry in a core follow-up section names. |
| `core-sections` | A section with the title of one of the core's sections, "ADLC" included, or a folded "ADLC run stats" block, in your text. |

These rules give a notice only:

- a sentence over 25 words, a paragraph over 40 words or a list item over 30 words;
- a section over its budget: Implementation or What changes 80 words, Testing or Evidence 50, Unknowns 60;
- a description over 250 visible words, plus up to 50 words of tables;
- `hard-wrap`: two prose lines next to each other.

Text in folded `<details>` blocks, code, link targets and HTML comments does not count as words.

A clean check proves only these rules. Then read the description once against "Write for people" and "Artifacts". Cut
each sentence that restates the spec. Check that every number and claim matches its source.

## Example

````markdown
## Why

[Support](https://example.com/support/basket) asked for saved baskets to survive a restart. Shoppers can return and check out at once.

- See [spec](https://github.com/example/shop/blob/8d12ca4/.adlc/changes/T-01EXAMPLE/spec.md).

## What it solves

- A restart emptied every saved basket.
- Shoppers had to add each item again.

## What changes

The table shows what a shopper sees after a restart.

| Case | Before | After | Verdict |
| --- | --- | --- | --- |
| Service restart | Basket is empty | Basket is restored | Better |

## Evidence

- CI proved that saved baskets survive a restart and expired baskets stay removed.

## Unknowns

- Please check the basket wording before merge.
- The mutation step ran no mutants on this change, so no mutant tested the new tests.
````

## Before and after

**Before**

````markdown
## Unknowns

Review round 1 found F-1 at `a1b2c3d`, round 2 reviewed `d4e5f6a`, and the final revision `f7a8b9c` has commits that no review saw; F-2 is deferred to a follow-up and the reviewer must decide whether this pull request can merge with that gap.
````

**After**

````markdown
## Unknowns

- Please decide whether this can merge before the follow-up fixes F-2.

<details>
<summary>Review history</summary>

- Round 1 found F-1 at `a1b2c3d`.
- Round 2 reviewed `d4e5f6a`.
- No review saw revision `f7a8b9c`.

</details>
````
