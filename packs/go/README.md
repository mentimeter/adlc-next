# Go pack

The Go pack lets the core check Go code and prove its tests. It owns `.go` files. [`pack.json`](pack.json) lists its
commands and file globs. The contract rules for every pack are in
[contract 11.1](../../docs/contract.md#111-language-pack).

The pack is a first version. [What the pack does not do yet](#what-the-pack-does-not-do-yet) lists its limits. Read
them before you rely on a Go run.

## Install the tools

The pack runs `go` and `gofmt` from your `PATH`. Both ship with the Go toolchain. The pack needs Go 1.21 or later:

```sh
go version
```

- If `adlc-next doctor` reports `pack-tools go: missing`, install Go 1.21 or later.
- `adlc-next init` and `adlc-next doctor` detect the pack from a `go.mod` file at the top of the repository.
  `init` proposes `go test ./...` as the test command.
- If you cannot install the tools, tell the owner. After a handover, the owner can fix the setup and reply `retry`.

## What the pack checks

| Step | Checks |
|---|---|
| `test-first` | `gofmt` on the changed Go files. |
| `static-checks` | `gofmt` on the changed Go files, then `go vet` on the packages of the changed files. |
| `build` | `go test -json` results: each test file of `test-first` ran and passed. |

- The format check runs `gofmt -l -d {files}` and fails when `gofmt` lists a file. The output shows the change that
  `gofmt` wants. The check changes no file.
- The vet check runs `go vet` on one `./<folder>` argument for each folder that holds a changed Go file. `go vet`
  checks a whole package, not only the changed lines.
- `go vet` does not run at `test-first`. Its output has no `file:row:col: error:` lines that the core can read.
- The core starts commands without a shell.

## Per-test results

`build` proves the tests of `test-first` from the JSON that `go test -json` prints. You do not set anything up.
The core adds `-json` to your test command, copies its standard output into a results file and reads it.

- The pack reads only top-level tests. A subtest counts for its parent test.
- A test file counts as proven when each test function that it declares passed. A skipped test is refused.
- A `_test.go` file that declares no test function, such as a helper or a file with only `TestMain`, needs no
  results. The run records it as unproven.
- The core finds the test file of a test from the `module` line of the root `go.mod` and the `func TestName(`,
  `func ExampleName(` and `func FuzzName(` declarations in the `_test.go` files of the package folder.
- `build` refuses a results file that is missing, older than the start of the run, not JSON, or from a package outside
  the module.
- The core refuses a test command that sets `-json`, `-c`, `-list` or `-exec` itself. [The contract](../../docs/contract.md#per-test-results-at-build)
  has the exact rule.

## Related tests

With `test.selection` set to `related`, or to `auto` when the core picks related tests, the core narrows the test command
`go test ./...` to the packages that the change can reach:

- A changed source file selects its own package and each package in the module that imports it, directly or not.
- A changed `_test.go` file selects only its own package.
- When the change reaches every package, the core runs the command as you wrote it.
- A change to `go.mod`, `go.sum`, `go.work` or a non-Go file needs a plan: the core asks for a test plan.
- The core keeps these options: `-race`, `-short`, `-v`, `-count=1`, `-failfast`, `-cover` and `-shuffle=on`.
  A command with another option, or with named packages, needs a plan.

The core reads the `import` declarations of the Go files. It does not run `go list`. [The contract](../../docs/contract.md#import-related-changes)
has the exact rule.

## What the pack does not do yet

- **No mutation.** The pack has a grammar but no `rules.json`, so `mutation` has nothing to generate for Go.
- **No Go security lint.** The pack has no `lint.json`. The shared text rules still check every changed file.
  See the [lint guide](../../crates/adlc-lint/README.md).
- **No `go vet` at `test-first`.** `go vet` runs at `static-checks` only.
- **No linter.** Add `staticcheck`, `golangci-lint` or another tool as a repository check. See
  [repository checks](../../docs/configuration.md#repository-checks).
- **Build tags are ignored.** The import scan reads every `.go` file, whatever its `//go:build` line says. It can
  select a package that the build would leave out. It never leaves a package out that it should select.
- **`gofmt` also runs on `testdata` files.** `go` skips those folders. `gofmt` does not, because the core names each
  file.
- **No workspace mode.** A folder with its own `go.mod` is a separate module. The scan skips it.
- **Tested on Linux.** CI runs the Go tests on Linux. The macOS and Windows suites run only on request.

## Repository settings

Set your test command, and add a linter if you use one:

```json
{
  "test": { "command": "go test ./..." },
  "repositoryChecks": [
    { "name": "staticcheck", "kind": "lint", "command": "staticcheck {packages}", "paths": ["**/*.go"] }
  ]
}
```

- The run reads these settings from `.adlc/config.json` at the run base, or at `HEAD` when the base has no test
  command. Choose the commands before the run starts.
- `{packages}` expands to one `./<folder>` argument for each folder that holds a changed Go file.
  [Contract 11.1](../../docs/contract.md#static-checks) gives the rules.

## Test files

Test files match `testFiles` in [`pack.json`](pack.json): files named `*_test.go`, at any depth. So `test-first` can
write them. The core does not mutate them.

These calls count as a skip when a change adds them to an existing test file: `Skip(`, `Skipf(` and `SkipNow(` on
`t`, `b` and `f`. The full list is `testFocusSkipMarkers` in [`pack.json`](pack.json).

## The grammar

`go.wasm` is the unchanged `tree-sitter-go.wasm` file from the
[tree-sitter-go 0.25.0](https://www.npmjs.com/package/tree-sitter-go/v/0.25.0) package. It is the same file as the
[v0.25.0 release](https://github.com/tree-sitter/tree-sitter-go/releases/tag/v0.25.0) asset.
Its MIT licence is in [LICENSE](LICENSE). Its SHA-256 is
`9504573f352b20be7f2f1911754d710622aedc15afff16d5ed8fb5645681aee7`. Verify it from this folder:

```sh
shasum -a 256 -c grammars.sha256
```

To update the grammar:

1. Download a release asset.
2. Verify its published provenance and checksum.
3. Record the version and checksum here and in [`grammars.sha256`](grammars.sha256).
4. Keep the grammar licence next to it.
5. Run the workspace tests.

## Test it

The synthetic [Go module](../../conformance/packs/go/module) has a package, a package that imports it, and an
unrelated package. The pack scenarios run real `go` on it. Without `go`, they print `skipped: …` locally.

Run the pack scenarios from the repository root:

```sh
cargo nextest run -p adlc-packs --test it go_pack go_step
```
