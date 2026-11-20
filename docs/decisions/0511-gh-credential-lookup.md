# GitHub CLI as a credential source

Issue #511. The rules are in [contract §7.2](../contract.md#72-for-the-agent).
This replaces the rejection of invoking `gh` in [the existing-work decision](0324-existing-work.md) only for
credential lookup.

## Problem

A person may have signed in with `gh` without setting a token in the environment. A GUI-launched harness may also
have a different PATH from the person's terminal. The core can then report a missing token even though a login exists.

## Decision

The core's pull-request client prefers `GH_TOKEN`, then `GITHUB_TOKEN`. When both are absent or empty, it can ask
`gh auth token` for the API destination's GitHub host, with a bounded, non-interactive lookup. `ADLC_NEXT_GH` selects
the executable when the harness cannot find it on PATH. A failed lookup is a missing credential; it never grants
an approval. Do not copy token values or command output to errors or logs.

Keep API operations in the core's GitHub client through trusted `curl`. `gh` supplies credentials only, so its
output does not replace host response validation. The pull-request gate keeps its separate credential rules.
