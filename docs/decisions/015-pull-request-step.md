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

The current path guard treats `gh pr create` as an unknown shell command and denies it with an empty write scope.
The scripted lifecycle switches the fake host instead of executing that command. Before the real harness run,
define a narrow command rule for pull-request creation without broadening the step's file writes.
