# A red main

## Decision

The CI session or whoever is free fixes open issues labelled `main-red`.
Stop merging unrelated changes until a fix or revert merges.
If no fix merges within two hours of the failure, open a revert pull request for the commit that broke `main`.
The owner merges that revert with bypass. The watch does not revert commits.

Ubuntu, macOS, the secret scan, scripts and a broken workflow file stop merges.
An unknown failed job also blocks: treat it as required until it is understood.
A Windows-only failure gets `main-windows`. It is a signal, not a block, and does not stop other work.

## Watch

[Main watch](../../.github/workflows/main-watch.yml) reads completed CI runs on `main`, opens or updates one marked issue on failure, and comments and closes it on success.
CI completion nudges it; a half-hourly schedule also reads runs by workflow file so an invalid `ci.yml` cannot hide behind a different run name.

[The script](../../.github/scripts/main-watch.ts) ignores fork and pull request runs.
It skips cancelled or inconclusive runs and uses the previous decisive run.
It records each run and attempt once, and swaps `main-red` and `main-windows` as the failure changes.

## Before merging

[wait-checks.sh](../../scripts/wait-checks.sh) checks open `main-red` issues after all required checks pass.
It exits 3 if one exists or if the issue query fails. Check authentication and retry a failed query.
Set `ADLC_MAIN_FIX=1` only when this pull request fixes `main`; that skips the issue query, not the required checks.
