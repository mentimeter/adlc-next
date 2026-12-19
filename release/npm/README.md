# Release packaging

This folder builds the npm packages and checks the release. It is for maintainers.

## Test

Run the tests with Node.js 24 and npm 11. They have no dependencies.

```sh
node --test 'release/npm/test/*.test.mjs'
```

## Commands

| Command | What it does |
|---|---|
| `node release/npm/pack.mjs <version> <binaries-folder> <tarballs-folder>` | Packs all four packages. |
| `node release/npm/pack.mjs check-tag <tag> <version>` | Checks the release tag. |
| `node release/npm/pack.mjs publish <version> <tarballs-folder>` | Publishes the packages. |

- Input binaries are named `adlc-next-<version>-<Rust target>`.
- Add `darwin-arm64` as the last argument of the pack command for a local two-tarball check.
- The main package always pins the three platform packages to the exact version.
- Publishing sends the platform packages first and the launcher last. It skips versions already published.
  It refuses a pre-release version: pre-releases are not published to npm.

### Check a local install

1. Start a local registry: `node release/npm/test/registry.mjs <tarballs-folder> <registry-url-file>`.
2. Wait for the URL file. Pass its contents to `npm install --registry` in a temporary project.
3. Stop the registry after the check.

The registry binds only to loopback and has no outside dependencies.

## The release workflow

- On pull requests and manual runs, the workflow is a dry run.
- Only a pushed `v<version>` tag can publish. The tag must point to a commit on `main`.
- The full CI suite must have passed on the tagged commit, in a push to `main`, a merge queue run or a manual CI run.
  Pull requests run only the tests that their changes can affect, so their runs do not count. The `full-ci` job
  waits for a run that is still going, and stops the release before any build when no such run passed.
- When the tagged commit has no passed full run, for example because a newer push cancelled it or a push of several
  commits ran CI only on the last one, run CI by hand on the tag: `gh workflow run ci.yml --ref <tag>`. A manual run
  tests the head of the ref it gets, so a run on `main` would test another commit. When it has passed, rerun the
  release.
- A pull request runs the workflow only when release files change. It builds only the
  Linux targets and skips npm packing. Run it by hand on the branch to check all three targets.
- The workflow uses npm trusted publishing, not a stored npm token.
- Only the `release` job uses the `release` environment, so a release needs one approval.
- Only the `release` job can write. The jobs before it build and check the artifacts with read-only access.
- After approval, the `release` job stages a draft GitHub Release. For stable versions, it then publishes to npm. It
  publishes the draft last, and only when every step before succeeded.

### Before the first stable release

- Make the repository public. npm provenance needs it.
- Create all four npm packages in the scope. Configure a trusted publisher for each one: this repository, workflow
  `release.yml`, environment `release`.
- Protect the `release` environment with a reviewer and a `v*` deployment-tag rule.
- Allow only maintainers to create `v*` tags.

## Pre-releases

The owner pushes `v<version>` after the version change reaches `main`.

- A version with a `-` makes a GitHub pre-release with three archives and `SHA256SUMS`. The raw binaries stay in the workflow artifacts for npm packaging.
- The published `v0.1.0-alpha.6` release has raw binaries and a macOS archive; its archive uses `SHA256SUMS.archives`.
- npm publishing is skipped. The offline packaging and install checks still run.

The targets are `aarch64-apple-darwin`, `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`.
The binaries are not signed or notarized by Apple.
[Getting started](../../docs/getting-started.md#1-install-the-binary) shows how to download and check one.
