# Add a PR intake gate that closes PRs without an allowlisted author or an accepted issue

## Intent

Tracking issue #263. The repository will go public, and only maintainers write code here. Anyone can open a pull
request on a public repository, so a gate checks every new pull request the same way. A pull request stays open when
its author is on the maintainer list, or when it links an issue that is a bug report or has been accepted. Every other
pull request is closed with a clear reason, and opens again by itself once it qualifies.

## Done when

1. A pull request by someone on the maintainer list stays open. The list ignores upper and lower case, and bots pass only when they are on it.
2. A pull request that links an issue in this repository marked as a bug or as accepted stays open, whether it links it as the issue it fixes or as "part of" it.
3. A pull request with no linked issue, or whose issues are neither bugs nor accepted, is closed, gets a marker label and one comment that names the reason. Issues in other repositories do not count.
4. A draft is left alone until it is ready for review, and when the maintainer list is empty or missing the gate changes nothing and only logs a warning.
5. When an issue gets the bug or accepted mark, or someone asks for a recheck, every pull request the gate closed for that issue opens again, loses the marker label, and its comment is rewritten to say it was reopened and why.
6. When a pull request that the gate reopened fails again, for example because its bug mark was removed, it is closed again and the same comment is rewritten back to the closing reason. No second comment appears.
7. An author who reopens a pull request that still fails sees it closed again with no new comment, and a pull request that a maintainer closed by hand is never reopened by the gate.
8. If a pull request cannot be reopened because its branch is gone, the gate says so in one comment, at most once.
9. Only the gate's own comment counts. A comment by anyone else that copies the gate's hidden marker is ignored, and two gate runs at the same time still leave only one gate comment.
10. The gate never runs code from the pull request and uses only the repository's built-in, least-privilege access.

## Behavior choices

- Bots are treated like people: they pass only through the maintainer list.
- There is no other way through: not by organisation membership, repository permission, commit email, or by changing
  only documents or tests.
- The closing comment points to the bug report and feature request forms and to the contribution guide, even though
  those files are added by a separate change.

## Out of scope

- Adding the issue forms or the contribution guide.
- Setting the maintainer list itself or creating the labels in repository settings.
- Changing the existing CI, release or gate checks.

---

## Appendix

### Changes

- New [`.github/scripts/pr-intake.ts`](../../../.github/scripts/pr-intake.ts):
  - A pure `decide` function. Inputs: author login, allowlist string, draft flag, PR state (`open`/`closed`), PR labels,
    linked issues (number, labels), and the existing trusted gate comment (id, body) or none, plus whether a
    branch-gone notice exists. Output: a verdict (`skip`, `pass`, `fail`) with a reason, and an ordered list of
    actions (`close`, `reopen`, `addLabel`, `removeLabel`, `createComment`, `updateComment`).
  - Pure helpers, exported for tests: `parseAllowlist`, `isAllowed`, `normalizeActor` (GraphQL `Bot` adds `[bot]`),
    `parsePartOf` (body `Part of #N`), `findGateComment` (author `github-actions[bot]` and marker), comment text
    builders for closed, reopened and branch-gone states, each with its hidden marker.
  - A thin GitHub layer with `fetch` and `GITHUB_TOKEN`: GraphQL for the PR, its author, labels, comments and
    `closingIssuesReferences` (filtered to this repository); REST for `Part of #N` issues (dropped when
    `repository_url` is not this repository), state changes, labels and comments. Before `createComment`, re-read the
    comments and update instead when a trusted gate comment now exists. A reopen refused by GitHub posts the
    branch-gone notice once.
  - An entry point reading `GITHUB_EVENT_NAME` and `GITHUB_EVENT_PATH`: a PR event checks that PR; an `issues` label
    event for `bug` or `accepted` finds open or gate-closed PRs that reference the issue and checks each; a
    `/recheck-intake` comment on a PR checks that PR. The entry point runs only when the file is the main module, so
    the test file can import it.
- New [`.github/workflows/pr-intake.yml`](../../../.github/workflows/pr-intake.yml): `pull_request_target` (opened,
  reopened, edited, ready_for_review), `issues` (labeled, unlabeled, filtered to `bug`/`accepted` in `if`),
  `issue_comment` (created, filtered to PR comments starting with `/recheck-intake`). Top-level `permissions: {}`;
  the job grants `contents: read`, `pull-requests: write`, `issues: write`. Checks out the base branch only (no
  `ref`, `persist-credentials: false`), runs `actions/setup-node` pinned as in `ci.yml` with Node 24, then
  `node .github/scripts/pr-intake.ts`. `PR_INTAKE_ALLOWLIST` passes through `env` from `vars`. Concurrency per PR or
  issue number, not repository-wide.
- New [`.github/scripts/pr-intake.test.ts`](../../../.github/scripts/pr-intake.test.ts) with `node:test`.

### Implementation choices

- No `actions/github-script`, no npm install in the workflow, no runtime dependencies, no secrets.
- Labels and markers: `needs-accepted-issue`, `<!-- pr-intake:needs-accepted-issue -->`, and a separate
  `<!-- pr-intake:branch-gone -->` marker.
- No change to `CONTRIBUTING.md`, issue templates, other workflows or `docs/contract.md`. The owner authorised the new
  workflow and tests as part of the request.

### Test plan

Decision-table tests in `pr-intake.test.ts`, each a named `test` so it can be run alone:

- `allowlist passes`: case-insensitive match, bot via allowlist, bot not on list fails.
- `linked issue passes`: `bug`, `accepted`, via closing reference and via `Part of #N`.
- `failing pr closes`: no issue, issue with neither label, cross-repository link ignored; label, one comment, reason
  text names `#N`.
- `skips`: draft, empty and missing allowlist.
- `lift reopens`: gate-closed PR qualifies; reopen, remove label, visible comment text changes to reopened.
- `fail again`: lifted PR loses `bug`; close, add label, update the same comment back to the closing reason.
- `reopen by author` and `manual close stays closed`: close again without a new comment; no reopen without the label.
- `branch gone`: notice created once, not again when it exists.
- `trusted comment`: marker in a non-bot comment ignored; GraphQL bot login normalized; race re-read turns a create
  into an update.
- `safety`: reads the workflow file and asserts no PR `ref` checkout, no `npm`, no `github-script`, SHA-pinned
  actions, and no `secrets.` other than `GITHUB_TOKEN`.

Afterwards run the scripts test scope and `tsc --noEmit`.

### Checks

Check 1: `node --test --test-name-pattern=allowlist.passes .github/scripts/pr-intake.test.ts`
Check 2: `node --test --test-name-pattern=linked.issue.passes .github/scripts/pr-intake.test.ts`
Check 3: `node --test --test-name-pattern=failing.pr.closes .github/scripts/pr-intake.test.ts`
Check 4: `node --test --test-name-pattern=skips .github/scripts/pr-intake.test.ts`
Check 5: `node --test --test-name-pattern=lift.reopens .github/scripts/pr-intake.test.ts`
Check 6: `node --test --test-name-pattern=fail.again .github/scripts/pr-intake.test.ts`
Check 7: `node --test --test-name-pattern=reopen.by.author --test-name-pattern=manual.close.stays.closed .github/scripts/pr-intake.test.ts`
Check 8: `node --test --test-name-pattern=branch.gone .github/scripts/pr-intake.test.ts`
Check 9: `node --test --test-name-pattern=trusted.comment .github/scripts/pr-intake.test.ts`
Check 10: `node --test --test-name-pattern=safety .github/scripts/pr-intake.test.ts`
