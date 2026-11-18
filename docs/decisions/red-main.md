# A red main

## Decision

The CI session or whoever is free fixes open issues labelled `main-red`.
Stop merging unrelated changes until a fix or revert merges.
If no fix merges within two hours of the failure, open a revert pull request for the commit that broke `main`.
The owner merges that revert with bypass. The watch does not revert commits.

Ubuntu, the secret scan, scripts and a broken workflow file stop merges. While the repository is private, CI on `main`
runs no macOS or Windows job; see [Lean CI while the repository is private](0414-lean-private-ci.md).
An unknown failed job also blocks: treat it as required until it is understood.
A Windows-only failure gets `main-windows`. It is a signal, not a block, and does not stop other work.

## Watch

[Main watch](../../.github/workflows/main-watch.yml) reads CI runs on `main`, opens or updates one marked issue on failure, and comments and closes it on success.
CI completion nudges it; a half-hourly schedule also reads runs by workflow file so an invalid `ci.yml` cannot hide behind a different run name.
Closing the watch issue by hand while `main` is still red makes the next watch run open a new one; fix or revert instead.

[The script](../../.github/scripts/main-watch.ts) ignores fork and pull request runs.
It skips cancelled or inconclusive runs and uses the previous decisive run.
A newer push to `main` cancels the older run, so a superseded run is skipped this way.
It waits for a re-run to finish before deciding anything. A re-run that ends cancelled or inconclusive decides
nothing, and the watch does not fall back past it to an older run.
A green run closes the issue only if it ran and passed every job that failed in the run the issue last recorded.
It records each run and attempt once, and swaps `main-red` and `main-windows` as the failure changes.

## Before merging

[wait-checks.sh](../../scripts/wait-checks.sh) checks open `main-red` issues after all required checks pass.
It blocks on any open issue labelled `main-red`, so a hand-added label is a manual stop that the watch never clears; remove the label to lift it.
It exits 3 if one exists or if the issue query fails. Check authentication and retry a failed query.
Set `ADLC_MAIN_FIX=1` only when this pull request fixes `main`; that skips the issue query, not the required checks.
