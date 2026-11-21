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

Other pull requests are closed automatically. They reopen on their own once
they link a bug report or an accepted issue. Comment `/recheck-intake` on a pull
request to recheck it.

## Rules for every pull request

These rules come from [`AGENTS.md`](AGENTS.md), which holds the full set for people and agents.

- **One change per pull request.** Start from an issue with a short plan and its done-when checks.
- **The owner merges.** Do not merge your own pull request.
- **Protected areas need the owner's approval.** They are tests and rule vectors, CI workflows, certificate and gate
  code, release configuration and `docs/contract.md`.
- **Never weaken a test, a check or a vector to make a build pass.** If a check is wrong, say so in the pull request
  and leave it failing.
- **A contract change comes with its conformance tests,** in the same pull request.
- **A red `main` comes first.** While `main` is red, do not merge unrelated changes; fix or revert first. See
  [the red-main rule](docs/decisions/red-main.md).
- **Write as if the repository were public today,** including commit messages, issues and pull requests:
  - no names of internal repositories, people, channels, tickets or customers;
  - no credentials, tokens or keys, and no credential-shaped test strings in committed files;
  - synthetic test data only.
