# adlc-next

A tool that takes a code change from request to reviewed pull request, with an AI agent doing the work and a small core
checking each step. It is at the design stage: nothing is built yet.

The [pull-request tail](docs/decisions/015-pull-request-step.md) checks an open pull request after certification; personal `pullRequest.hold` leaves publication to the owner.

When GitHub hides the gate's author, [status updates](crates/adlc-gate/src/comment.rs) try marked bot comments newest first
within each group (`github-actions[bot]`, then other bots), skip only 403/404 edit errors, and create a comment only when
no eligible comment remains.

- [`docs/contract.md`](docs/contract.md): the formats and commands everything is built against.
- [`AGENTS.md`](AGENTS.md): rules for agents working in this repository.
- [`NOTICE.md`](NOTICE.md): where the ideas come from.
