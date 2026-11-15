# Add contributor docs and issue forms for the PR intake gate

## Intent

The repository will go public and is maintainer-led. Contributors need one place that explains how to report a bug, how to propose a feature and when a pull request is welcome. The message the intake gate posts when it closes a pull request already points to a contributing guide and to bug and feature forms that do not exist yet. This change adds them, and makes the gate create the labels it relies on so a fresh repository works from the start.

## Done when

1. The contributing guide says the project is maintainer-led, that issues and discussion are open to everyone, that a bug fix needs a linked bug report, that anything else needs an issue a maintainer marked accepted, and that other pull requests close automatically, reopen on their own once they link such an issue, and can be rechecked on request. It uses neutral wording and names no company, team or employee.
2. Opening a bug report uses a form that marks the issue as a bug.
3. Opening a feature request uses a form that adds no label; a maintainer marks it accepted later.
4. Contributors cannot open an issue without choosing one of the forms.
5. Every page the gate's closing message links to exists in the repository.
6. When the gate runs, it creates the accepted label and its own marker label, each with a short description, if they are missing. It leaves existing labels, including the bug label, untouched, and an already existing label is not an error.
7. The gate otherwise behaves exactly as before, and its existing tests pass unchanged.

## Behavior choices

- Label creation runs once per gate run, before the gate reads or changes any pull request.

## Out of scope

- Changing which pull requests the gate passes, closes or reopens, or the wording of its comments.
- Changing the workflow file, its triggers or its permissions.
- A code of conduct, a security policy or pull request templates.
- Adding or changing the bug label.

---

## Appendix

### Changes

- Add [`CONTRIBUTING.md`](../../../CONTRIBUTING.md) at the repository root.
- Add [`.github/ISSUE_TEMPLATE/bug_report.yml`](../../../.github/ISSUE_TEMPLATE/bug_report.yml) (issue form, `labels: [bug]`), [`.github/ISSUE_TEMPLATE/feature_request.yml`](../../../.github/ISSUE_TEMPLATE/feature_request.yml) (issue form, no `labels` key) and [`.github/ISSUE_TEMPLATE/config.yml`](../../../.github/ISSUE_TEMPLATE/config.yml) (`blank_issues_enabled: false`).
- In [`.github/scripts/pr-intake.ts`](../../../.github/scripts/pr-intake.ts), add an exported `ensureLabels` that creates `accepted` and `needs-accepted-issue` with `POST /repos/{repo}/labels` when a `GET /repos/{repo}/labels/{name}` returns 404, and treats a 422 on create as success. Call it from the `import.meta.main` entry before `runIntake`, only when the allowlist is set and the repository and token are valid.
- Add [`.github/scripts/contributor-docs.test.ts`](../../../.github/scripts/contributor-docs.test.ts) and [`.github/scripts/pr-intake-labels.test.ts`](../../../.github/scripts/pr-intake-labels.test.ts). The existing runner picks them up with no config change.

### Implementation choices

- Share one module-level GitHub request helper (same headers, `GITHUB_TOKEN`, error type and no echoed bodies) between `runIntake` and `ensureLabels`. `runIntake` keeps its signature and request sequence, so the existing fake-`fetch` tests, which fail on unexpected requests, stay unchanged.
- `ensureLabels` takes an injectable `fetch`, like `runIntake`. It never touches `bug`.
- Label descriptions stay under GitHub's 100-character limit.
- Tests read the YAML files as text with simple line checks; no YAML parser, no new dependency.
- The closing-comment link test calls `closedComment` without a repository, extracts each `blob/HEAD/<path>` link, and asserts the file exists relative to the repository root.

### Test plan

- `contributor-docs.test.ts`: tests named `CONTRIBUTING`, `bug-form`, `feature-form`, `blank-issues` and `closing-links`, one per outcome 1 to 5. The `CONTRIBUTING` test checks that the guide names `accepted`, `bug`, `/recheck-intake`, `Fixes #N` and maintainer-led.
- `pr-intake-labels.test.ts`: with a fake `fetch`, missing labels are created with a description; existing labels get no create call; a 422 on create does not throw; `bug` is never requested; another error status still throws.
- Existing `pr-intake*.test.ts` files are not edited.
- The core runs the configured package test command separately.

### Checks

Check 1: `node --test --test-name-pattern=CONTRIBUTING .github/scripts/contributor-docs.test.ts`
Check 2: `node --test --test-name-pattern=bug-form .github/scripts/contributor-docs.test.ts`
Check 3: `node --test --test-name-pattern=feature-form .github/scripts/contributor-docs.test.ts`
Check 4: `node --test --test-name-pattern=blank-issues .github/scripts/contributor-docs.test.ts`
Check 5: `node --test --test-name-pattern=closing-links .github/scripts/contributor-docs.test.ts`
Check 6: `node --test .github/scripts/pr-intake-labels.test.ts`
Check 7: `node --test .github/scripts/pr-intake.test.ts .github/scripts/pr-intake-review.test.ts .github/scripts/pr-intake-mutation.test.ts`
