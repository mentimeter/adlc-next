# Contributing

This project is maintainer-led. Issues and discussion are open to everyone.

## Report a bug

Use the [bug report form](.github/ISSUE_TEMPLATE/bug_report.yml) to describe what
happened, what you expected and how to reproduce it. The form applies the `bug`
label.

## Propose a feature

Use the [feature request form](.github/ISSUE_TEMPLATE/feature_request.yml) to
describe the problem and the outcome you want. Wait for a maintainer to mark the
issue `accepted` before opening a pull request.

## Open a pull request

A bug fix needs a linked bug report with the `bug` label. Link it in the pull
request description with `Fixes #N`, replacing `N` with the issue number.
Anything else needs a linked issue that a maintainer marked `accepted`.
Use `Fixes #N`, `Closes #N`, `Resolves #N`, or `Part of #N`.

Other pull requests are closed automatically. They reopen on their own once
they link a bug report or an accepted issue. Comment `/recheck-intake` on a pull
request to recheck it.

A pull request from someone on the maintainer allowlist can open without that
link. The allowlist is the repository variable `PR_INTAKE_ALLOWLIST`. Drafts
are skipped until they are marked ready for review.

## Shape of a change

Start from a GitHub issue with a short plan and its done-when checks. Keep a
pull request to one change. The owner merges.

Protected areas need the owner's approval: tests and rule vectors, CI
workflows, certificate and gate code, release configuration, and
`docs/contract.md`. Leave a failing test, check or vector in place when the
check is wrong, and say so in the pull request. A change to the contract comes
with the matching change to the conformance tests, in the same pull request.

## A red main

Fix or revert before merging unrelated work while an open issue is labelled
`main-red`. A Windows-only failure labelled `main-windows` is a signal, not a
block. See [the red-main rule](docs/decisions/red-main.md).

## Writing in this repository

Write every file, commit message, issue and pull request as if the repository
were public.

- No names of internal repositories, people, channels, tickets or customers.
- No credentials, tokens or keys, and no credential-shaped test strings in
  committed files. Build such strings at run time in tests.
- Test data is synthetic. Do not copy code, tickets or transcripts from a
  private repository.

## Where the rest lives

- [AGENTS.md](AGENTS.md) holds the working rules for an agent in this
  repository, including Rust and how a run is reviewed.
- [Getting started](docs/getting-started.md) is how to try the tool.
- [The contract](docs/contract.md) is the design.
