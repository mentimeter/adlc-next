# Instructions for agents

This repository holds `@mentimeter/adlc`, a tool that takes a code change from request to reviewed pull request. It is
being built as `adlc-next` until it replaces the existing tool. The design is in [`docs/contract.md`](docs/contract.md).
Read the sections that your change touches before you write code.

## This repository will be public

Write every file, commit message, issue and pull request as if it were public today. The history goes public too.

- No names of internal repositories, people, channels, tickets or customers.
- No credentials, tokens or keys of any kind, and no credential-shaped test strings in committed files. Build such
  strings at run time in tests.
- Test data is synthetic. Do not copy code, tickets or transcripts from a private repository.

## How work is done

- Each change starts from a GitHub issue with a short plan and its done-when checks.
- Keep a pull request to one change. Do not merge; the owner merges.
- **Protected areas** need the owner's approval: tests and rule vectors, CI workflows, certificate and gate code, release
  configuration, and `docs/contract.md`. Never weaken a test, a check or a vector to make a build pass. If a check is
  wrong, say so in the pull request and leave it failing.
- A change to the contract comes with the matching change to the conformance tests, in the same pull request.

## Rust

- Stable Rust. Format with `cargo fmt`; lint with `cargo clippy -- -D warnings`.
- No `unsafe` outside a boundary with another system; say why in a comment where it is used.
- Prefer the standard library. Add a dependency only when it removes real work, and say why in the pull request.
- Errors name the next action for the reader.
- The core holds all logic. Harness adapters only forward.

## Writing

Plain words, short sentences, active voice. Link a file or symbol when you name it. Do not restate in prose what a
script or a test already enforces.
