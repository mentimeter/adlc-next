# Pull request after certification

Proposed in #15.

The certificate closes the evidence chain before the agent opens the pull request. Keeping the closing action in
the core avoids an extra agent turn and prevents a pull request from certifying itself.

The optional tail checks GitHub through a read-only seam. It accepts an open pull request, including a draft, at
the certified commit with a description. The head repository must match the selected repository ignoring case.
Origin takes priority over `GITHUB_REPOSITORY`, so a fork workflow needs the upstream repository as origin.
The lookup reads the commit's first 100 pull requests. Without an open match, any merged match hands the run back
to the owner; otherwise the owner is told how to create a pull request. The endpoint omits closed-unmerged pull
requests, so there is no automatic reopen suggestion. Nothing merges.

Personal `pullRequest.hold` omits the tail, so a person can publish a certificate without opening a pull request.
The gate and ticket steps do not depend on this preference. No pull-request statement follows the certificate.

The lifecycle scenarios exercise Rust and TypeScript fixtures with scripted work, a loopback model gateway and a
switchable pull-request host. Real model runs and enabling the gate remain separate work.

The [shell path guard](../../crates/adlc-paths/src/shell.rs) recognizes pull-request reads in any step. Only the
pull-request step also recognizes create, description/title-only edit and reopen. Leading assignments and options,
editor/browser flags, ready, comment, merge, checkout, API calls and close remain unknown. Redirects still get normal
path checks. Broad steps retain their existing unknown-command allowance; this guard is not remote authorization.

Pass the title and description inline with `gh pr create --head <branch> --title "…" --body "<description>"` or
`gh pr edit N --body "<description>"`. The step may write no file, and heredocs are blocked. The lifecycle checks
the allowance through `Serve`, then switches the fake host instead of executing `gh` or contacting GitHub.

The check validates the certificate's subject before using its commit in an API path. Repeating a successful check
does not append another pull-request event when the recorded number and head commit are unchanged.
