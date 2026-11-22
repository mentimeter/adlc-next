# Lean CI while the repository is private

The target and package counts below record the original decision. See the [release workflow](../../.github/workflows/release.yml) for the current targets.

Private repositories pay for every runner minute, and a macOS or Windows minute costs a multiple of a Linux minute.
Before this decision, every push to `main` ran Ubuntu, macOS and 14 Windows jobs, pull requests ran the macOS suite,
and the release dry run built two macOS targets for any Rust change. This record replaces
[Ubuntu and Windows tests run after a merge](windows-after-merge.md) until the repository is public.

## Decision

- Pull requests, merge groups and `main` run [CI](../../.github/workflows/ci.yml): `rust (ubuntu-latest)`, `scripts`
  and `secret-scan`. Pull requests also run the [gate](../../.github/workflows/gate.yml). The Ubuntu jobs together run the
  whole suite that the macOS job ran before: format, both clippy runs, nextest, binary conformance and doc tests.
- Linux runs nextest in six shards, while a separate job runs format, clippy, conformance and doc tests. The required
  `rust (ubuntu-latest)` result job needs both jobs to pass and checks each shard's JUnit report against every shard's
  full nextest list. Missing, duplicate or extra tests and missing artifacts fail the result. The shards keep their own
  cache key, because the checks job builds no test binaries and finishes first. Six comes from model estimates made from
  one existing run's per-test timings ([#415](https://github.com/mentimeter/adlc-next/issues/415#issuecomment-7069128706)),
  not from a measured result; the shard matrix sets the count.
- The required checks are `rust (ubuntu-latest)` and `secret-scan`.
- No macOS or Windows job runs routinely, on pull requests or on `main`.
- [CI platforms](../../.github/workflows/platforms.yml) runs them on request:
  - The `ci:mac` label runs the macOS suite on a pull request. The `ci:windows` label runs the Windows lint, twelve
    test slices, conformance and the Windows result job.
  - Every check there starts with `on request / `. Each event reports every job, skipped when not wanted, and GitHub
    counts a skipped required check as passed. A shared name would let a skipped job stand in for a required check.
  - The suite runs when the label is added and again on every push while the label stays. Removing the label stops
    later runs. A label event never starts `ci.yml`, so the required checks are never re-run, cancelled or skipped.
  - A newer push cancels the older run of each labelled job. Another label, such as `bug`, cancels nothing.
  - A manual run (`workflow_dispatch`) runs either suite or both on any branch, including `main`.
  - It uses `pull_request`, never `pull_request_target`, with a read-only token, like `ci.yml`.
- A newer push to `main` cancels the older CI run on `main`. A manual CI run is never cancelled by a push.
- The [release](../../.github/workflows/release.yml) dry run on a pull request:
  - Runs only for files that change how binaries are built or packed: the release workflow, `release/**`, the
    fixture-table check script, `Cargo.toml`, `Cargo.lock`, `crates/*/Cargo.toml` and `rust-toolchain.toml`.
  - Builds and proves only the two Linux targets.
  - Checks a checksum for exactly the targets it built.
  - Does not pack or install npm packages, because the packages need all four binaries.
- A `v*` tag and a manual release run still build and prove all four targets, require exactly four checksums, pack
  five tarballs and install on macOS arm64 before any publishing job can run. Publishing needs `npm-install`, and
  `npm-install` needs `npm-pack`, which runs only on a full run.

## What this gives up

- A macOS-only or Windows-only failure is not found before a merge, nor after it, unless someone runs that suite.
  Code that touches paths, processes, signing, file locks or the shell differs most by platform; label those pull
  requests.
- [Main watch](../../.github/workflows/main-watch.yml) sees only `ci.yml`, so it reports no macOS or Windows failures.
  A failed `CI platforms` run is seen only by whoever started it. `main-windows` gets no new issues.
- A cancelled run on `main` is not a result. When pushes land close together, only the last commit is tested. A red
  result names that commit, though an earlier commit may have caused it.
- A pull request that changes release code proves only the Linux binaries and no npm packing or install. Run the
  release workflow by hand on the branch to prove all targets before a release tag. A release tag still fails before
  publishing if a macOS build or the npm install fails.
- A Rust change no longer runs the release dry run. CI still runs clippy without fixture tables, but the release-only
  checks, a static musl link and the absence of fixture tables in the release binary, run only for release files and
  tags.

## Main watch

- A cancelled run on `main` decides nothing, as before. The watch falls back to the previous decisive run.
- A cancelled or otherwise inconclusive re-run (`run_attempt > 1`) decides nothing either, and the watch does not fall
  back past it to an older run. The older run is not the result of that commit (#326).
- A green run closes the watch issue only when it ran and passed every job that failed in the run the issue last
  recorded. A Linux-only green run therefore cannot close an issue about a Windows or macOS failure, such as one
  opened before this change. Close such an issue by hand after a manual `CI platforms` run on `main` passes, or keep
  it open as a signal.
- A re-run of an older run on `main` joins the same concurrency group and cancels a newer running push run. Push again
  or re-run that run afterwards.

## Changing the required check

The required checks live in the `protect-main` ruleset, not in this repository. The owner changes them by hand; no
workflow or agent changes them. GitHub requires a check by its name, from the GitHub Actions app.

1. Before merging the change that adds this record, check that the pull request has passing `rust (ubuntu-latest)`
   and `secret-scan` checks. Nothing else produces `rust (macos-latest)` after this change, so the pull request cannot
   pass the old ruleset.
2. In the ruleset, add `rust (ubuntu-latest)` and remove `rust (macos-latest)` in one edit, with GitHub Actions as the
   source. Keep `secret-scan`. Change nothing else.
3. Merge the pull request right after.
4. Open pull requests made before the merge report `rust (macos-latest)`, not `rust (ubuntu-latest)`. Push to them or
   re-run their CI after updating them from `main`.
5. If the change is reverted, put `rust (macos-latest)` back as required in the same step.

`scripts/wait-checks.sh` reads the required checks from the ruleset, so it follows the change.

## Before the repository goes public

Standard GitHub-hosted runners are free for public repositories under GitHub's current terms. Check the terms and the
organisation's plan and policies first: larger runners, artifact and cache storage, and future changes can still cost.

Restore in this order, one pull request each, and check every item:

- [ ] **macOS on pull requests.** Put `macos-latest` back in the `rust` matrix of `ci.yml`, keeping `ubuntu-latest`.
  Make `rust (macos-latest)` required again, next to `rust (ubuntu-latest)` and `secret-scan`, after the pull request
  that adds it has a passing `rust (macos-latest)` check. Remove the macOS job from `platforms.yml` and the `ci:mac`
  label from the repository.
- [ ] **Windows on `main`.** Move the Windows jobs back into `ci.yml`, run on `push` and `workflow_dispatch` as before
  this record. Keep `rust (windows-latest)` not required, as [the Windows record](windows-after-merge.md) decided.
  Main watch then labels Windows-only failures `main-windows` again. Keep `ci:windows` for pull requests only if it
  is still wanted; otherwise remove `platforms.yml` and the label.
- [ ] **Full release dry run on pull requests.** In `release.yml`, put `crates/**` and `conformance/**` back in the
  `pull_request` paths, and make the plan step build every target on every event, so `full` is always true. Then
  checksums require four files, and npm packing and the macOS install run on pull requests again. Move
  `aarch64-unknown-linux-musl` to `ubuntu-24.04-arm`.
- [ ] **This record.** Mark it replaced, and update [the red-main rule](red-main.md) and `release/npm/README.md`.
