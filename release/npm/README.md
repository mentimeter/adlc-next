# Release packaging

Run the dependency-free tests with Node.js 24 and npm 11:

```sh
node --test 'release/npm/test/*.test.mjs'
```

`node release/npm/pack.mjs <version> <binaries-folder> <tarballs-folder>` packs all four packages.
Inputs are named `adlc-next-<version>-<Rust target>`. Add `darwin-arm64` as the last argument for a
local two-tarball proof. The main package always pins all three optional packages to the exact version.
`node release/npm/pack.mjs check-tag <tag> <version>` checks the release tag.
`node release/npm/pack.mjs publish <version> <tarballs-folder>` publishes platform packages before the
launcher, skips versions already published, and uses the `next` dist-tag for prereleases.

For a local install, start `node release/npm/test/registry.mjs <tarballs-folder> <registry-url-file>`.
Wait for the URL file, then pass its contents to `npm install --registry` in a temporary project.
Stop the registry after the check. It binds only to loopback and has no external dependencies.

The release workflow is a dry run on pull requests and manual dispatch. Only a pushed `v<version>` tag
can publish. While the repository is private, a pull request runs it only for release files and builds only
the Linux targets, without npm packing; run it by hand on the branch to prove all three targets. See
[the decision](../../docs/decisions/0414-lean-private-ci.md). Before the first stable release:

- Make the repository public: npm provenance requires it.
- Bootstrap all four npm packages in the scope. Configure each trusted publisher for this repository,
  workflow `release.yml`, environment `release`.
- Protect the `release` environment with a reviewer and a `v*` deployment-tag rule.
- Restrict creation of `v*` tags to maintainers.

The workflow uses npm trusted publishing, not a stored npm token. It never creates that setup.
A release needs approval of the `release` environment for the `release`, `npm-publish` and `publish-release` jobs.
The tag must point to a commit on `main`. Approval stages a draft GitHub Release, then npm publishing
runs for stable versions. A final approved job publishes a stable draft only after npm succeeds.

## Pre-releases

The owner pushes `v<version>` after the version change reaches `main`. A version containing `-`, such as
`0.1.0-alpha.6`, produces a GitHub pre-release with three binaries and `SHA256SUMS`. npm publishing is
skipped; the offline packaging and install checks still run before the draft is staged and published.

While the repository is private, testers need read access and must run `gh auth login` first.
Download the binary for your Rust target in an empty folder. No Rust toolchain is needed. For macOS arm64:

```sh
V=0.1.0-alpha.1
T=aarch64-apple-darwin
gh release download "v$V" -R mentimeter/adlc-next -p "adlc-next-$V-$T" -p SHA256SUMS
# Check the checksum with the command for your OS:
# macOS:
grep -F "  adlc-next-$V-$T" SHA256SUMS | shasum -a 256 --check --strict
# Linux:
grep -F "  adlc-next-$V-$T" SHA256SUMS | sha256sum --check --strict
# Continue only if the checksum check succeeds.
chmod +x "adlc-next-$V-$T"
./adlc-next-"$V"-"$T" --version
```

The current Linux targets are `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`.
Past releases may also include an Intel Mac binary. New releases support macOS arm64 only.
The binaries are unsigned and not notarized. On macOS, browser downloads
may carry a quarantine flag. After verifying the checksum, remove that flag if needed:
`xattr -d com.apple.quarantine "adlc-next-$V-$T"`.
