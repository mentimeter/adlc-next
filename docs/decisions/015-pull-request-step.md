# Pull request after certification

Proposed in #15.

The certificate closes the evidence chain before the agent opens the pull request. Keeping the closing action in
the core avoids an extra agent turn and prevents a pull request from certifying itself.

The optional tail checks GitHub through a read-only seam. It accepts only an open pull request at the certified
commit with a description. It never merges. A merged pull request hands the run back to the owner.

Personal `pullRequest.hold` omits the tail, so a person can publish a certificate without opening a pull request.
The gate and ticket steps do not depend on this preference. No pull-request statement follows the certificate.

The lifecycle scenarios exercise Rust and TypeScript fixtures with scripted work, a loopback model gateway and a
switchable pull-request host. Real model runs and enabling the gate remain separate work.

The [shell path guard](../../crates/adlc-paths/src/shell.rs) recognizes a fixed list of `gh pr` commands that write
no local files. They can run with an empty write scope, even when tests are frozen. Leading options and commands
outside that list remain unknown; merge, checkout, API calls and close stay denied in the pull-request step.
Redirects still get normal path checks. The lifecycle checks this allowance through `Serve`, then switches the fake
host instead of executing `gh` or contacting GitHub.
