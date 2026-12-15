# Security policy

Report a security problem privately. Do not open a public issue, discussion or pull request for it.

## Report a problem

1. Open the [Security tab](https://github.com/mentimeter/adlc-next/security) of this repository.
2. Select **Report a vulnerability**. This opens a private advisory that only you and the maintainers can see.
3. Say what is affected, how to reproduce it and what an attacker can do with it.

Do not put real secrets, private code or customer data in the report. Use synthetic data.

## After you report

- A maintainer replies in the advisory.
- The maintainers fix the problem in private. They publish the advisory with the release that fixes it.
- The advisory credits you, unless you ask not to be named.

## Supported versions

Only the latest release gets security fixes. adlc-next has no stable release yet, so update to the latest
prerelease before you report.

## Scope

- In scope: the code in this repository, its release binaries and, once they are published, its npm packages.
- Out of scope: the tools that adlc-next runs, such as git, a coding harness or a model provider. Report those to
  their own maintainers.
