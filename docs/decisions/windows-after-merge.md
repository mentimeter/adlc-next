# Ubuntu and Windows tests run after a merge

While the repository is private, [Lean CI while the repository is private](0414-lean-private-ci.md) replaces the
lists below: Ubuntu runs on pull requests and is required, and macOS and Windows run only on request. Its checklist
restores the Windows jobs on `main`.

Windows is not a first-release target (the release builds macOS and Linux), and its test shards were the slowest and
the least stable part of CI. They are the source of most flaky-test issues and take about 20 minutes with the whole
run.

## Decision

- Pull requests run macOS and the secret scan. Those are the required checks.
- The Ubuntu and Windows jobs run on every push to `main` and on demand (`workflow_dispatch`), not on pull requests.
- The checks `rust (ubuntu-latest)` and `rust (windows-latest)` are not required. A red Ubuntu or Windows run on `main`
  is a signal to fix, not a block for other work. A Linux-only failure is found after the merge, not before it.

## What stays

- The Windows code, the Windows path rules that apply on every host, and the contract text about them.
- The open Windows issues. Fix them as before; a change that touches Windows code can run the jobs by hand.

## Turning it back on

Add `rust (ubuntu-latest)` or `rust (windows-latest)` to the required checks of the `protect-main` ruleset and remove
the matching `if` lines from `.github/workflows/ci.yml`.
