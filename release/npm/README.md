# Release packaging

Run the dependency-free tests with Node.js 24 and npm 11:

```sh
node --test 'release/npm/test/*.test.mjs'
```

`node release/npm/pack.mjs <version> <binaries-folder> <tarballs-folder>` packs all five packages.
Inputs are named `adlc-next-<version>-<Rust target>`. Add `darwin-arm64` as the last argument for a
local two-tarball proof. The main package always pins all four optional packages to the exact version.
`node release/npm/pack.mjs check-tag <tag> <version>` checks the release tag.
`node release/npm/pack.mjs publish <version> <tarballs-folder>` publishes platform packages before the
launcher, skips versions already published, and uses the `next` dist-tag for prereleases.

For a local install, start `node release/npm/test/registry.mjs <tarballs-folder> <registry-url-file>`.
Wait for the URL file, then pass its contents to `npm install --registry` in a temporary project.
Stop the registry after the check. It binds only to loopback and has no external dependencies.

The release workflow is a dry run on pull requests and manual dispatch. Only a pushed `v<version>` tag
can publish. Before the first release:

- Make the repository public: npm provenance requires it.
- Bootstrap all five npm packages in the scope. Configure each trusted publisher for this repository,
  workflow `release.yml`, environment `release`.
- Protect the `release` environment with a reviewer and a `v*` deployment-tag rule.
- Restrict creation of `v*` tags to maintainers.

The workflow uses npm trusted publishing, not a stored npm token. It never creates that setup.
A release needs approval of the `release` environment for the `release`, `npm-publish` and `publish-release` jobs.
The tag must point to a commit on `main`. Approval stages a draft GitHub Release, then npm publishing
runs. A final approved job publishes the draft only after npm succeeds.
