# Let CodeQL push runs on main finish

## Intent

When several pull requests merge to main close together, a new CodeQL run cancels the one in progress. The cancelled run still uploads results, and GitHub then shows "CodeQL exited with errors". Only pull request runs should cancel each other; runs on main should finish.

## Done when

1. In the CodeQL workflow, a new run cancels an older run in progress only for pull request events. Push, schedule and manual runs finish.

## Behavior choices

- No new test: the change is one line of workflow settings, and the repository has no tests for workflow files.

## Out of scope

- The "Path filters have no effect for Go" note. It is a harmless suggestion, because Go uses autobuild.
- Other workflows. The `ci.yml` workflow has the same setting, but it does not upload CodeQL results.
- The concurrency group key and the language lists stay as they are.
- Cutting the cost of extra scans on main. A burst of merges costs at most one more full scan, because GitHub keeps one pending run per group.

---

## Appendix

### Links

- [`.github/workflows/codeql.yml`](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/.github/workflows/codeql.yml#L16-L18): the `concurrency` block. Line 18 cancels in-progress runs for `pull_request` and `push`. Changes.
- [`.github/workflows/codeql.yml`](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/.github/workflows/codeql.yml#L1-L3): the header comment. It does not describe cancellation, so it stays.
- [`.github/workflows/release.yml`](https://github.com/mentimeter/adlc-next/blob/8d3d4dfbc6e349cdb1b4c08b06fc98b0e6b2e9c9/.github/workflows/release.yml#L23-L24): already uses the target form `${{ github.event_name == 'pull_request' }}`. Unchanged.

### Changes

- `.github/workflows/codeql.yml`: set `cancel-in-progress: ${{ github.event_name == 'pull_request' }}` (drop the `|| github.event_name == 'push'` part). Check 1.

### Implementation choices

- Keep the expression form used in `release.yml`, so the repository uses one pattern for "cancel only pull requests".

### Test plan

- Unchanged: these tests do not read the workflow concurrency setting.
  - `.github/scripts/codeql-alerts.test.ts`
  - `.github/scripts/codeql-gate.test.ts`
  - `.github/scripts/release-gate.test.ts`
  - `apps/site/scripts/build.test.ts`
  - `crates/adlc-next/tests/build/pull_request_step.rs`
- CI parses the workflow file when it runs on the pull request.

### Checks

Check 1: `grep -xE "  cancel-in-progress: .[{][{] github.event_name == 'pull_request' [}][}]" .github/workflows/codeql.yml`
