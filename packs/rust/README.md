# Rust pack

The Rust pack lets the core check, lint and mutate Rust code. [`pack.json`](pack.json) lists its commands and file
globs. The contract rules for every pack are in [contract 11.1](../../docs/contract.md#111-language-pack).

## Install the tools

The pack runs Cargo from your `PATH`. Install Rust with rustup, then fetch the dependencies:

```sh
cargo fetch
```

- The pack runs `cargo check` with `--offline`. Run `cargo fetch` first, so the dependencies are present.
- If you declare `rustfmt` or Clippy as repository checks, install their components: `rustup component add rustfmt
  clippy`.
- If `adlc-next doctor` reports `pack-tools rust: missing`, install the program it names.
- If a step refuses with `setup`, install the tools, then call done. A `setup` refusal does not spend a try.
- If you cannot install the tools, tell the owner. After a handover, the owner can fix the setup and reply `retry`.

The security lint needs no extra tool. It runs inside the core.

### Mutation without a rebuild for each mutant

The pack builds every mutant of a change once, in a private copy of the source. Each mutant is behind a switch, so a
mutant costs one test run. [`rules.json`](rules.json) holds the text of the switch.

- The copy and its build are in the run's state folder. The pack builds there with `CARGO_TARGET_DIR`, so your own
  `target` folder and your source files stay as they are.
- The copy holds the files that Git lists. A test command that needs an ignored file fails on the copy. Then each
  mutant runs the classic way: the core writes it into your source, rebuilds and restores the source.
- A mutant that does not compile behind a switch also runs the classic way. An example is a number in an array
  length.
- Each mutant runs only the tests that reached it, by their exact names (`-- --exact`). A test that reached the mutant
  only from a thread or a program that it started runs its whole test target instead.
- A crate without the standard library has no switch, because the switch reads a file.
- [Switched build](../../docs/contract.md#mutation-switched-build) in the contract gives the rules.

### Optional: faster mutation

For a mutant without a switch, mutation can run only the test targets that cover its line first. For that, the pack
needs `llvm-profdata` and `llvm-cov` from the toolchain:

```sh
rustup component add llvm-tools
```

- Without the component, mutation still works. Each mutant then runs every test of its test command, and the step
  summary says so.
- `adlc-next doctor` does not check the component. The mutation summary names it when it is missing.
- The measured build uses `RUSTFLAGS=-C instrument-coverage` in a folder of its own. It does not use the flags of a
  `RUSTFLAGS` variable or of `build.rustflags` in your Cargo configuration.
- [Covering tests](../../docs/contract.md#mutation-covering-tests) in the contract gives the rules.

## What the pack checks

| Step | Checks |
|---|---|
| `test-first` | The compile check for the nearest package of the changed tests, then the security lint on changed tests |
| `static-checks` | The compile check on the whole project and the security lint, with no exceptions |
| `mutation` | `cargo check` on the unmutated code, on a switched copy that does not build, and on each mutant that fails the tests the classic way |

The compile check is `cargo check --offline --all-targets`. When all changed files of a step share one package below the
repository root, the check at `test-first` and in mutation's static checks runs with `--manifest-path
<package>/Cargo.toml`. Otherwise it runs on the whole project. [Nearest package](../../docs/contract.md#nearest-package)
in the contract gives the rules.

The pack has no format check and no linter check. Add your formatter and linter, such as `rustfmt` and Clippy, as
repository checks. See [repository checks](../../docs/configuration.md#repository-checks). For example:

```json
{
  "repositoryChecks": [
    { "name": "format", "kind": "format", "command": "rustfmt --check --edition 2024 {files}", "paths": ["**/*.rs"] },
    { "name": "clippy", "command": "cargo clippy --offline --all-targets -- -D warnings", "paths": ["**/*.rs", "**/Cargo.toml", "Cargo.lock"] }
  ]
}
```

- The format check has `"kind": "format"`, so it also runs at `test-first` on the changed tests.
- Clippy has no `kind`, so it runs only at `static-checks`. Clippy compiles the code. A lint check also runs at
  `test-first`, where it would refuse a new test that calls code that does not exist yet. The pack's compile check
  allows that at `test-first`.

A check can create `Cargo.lock` when the repository does not commit one. The pack declares it in `checkOutputs`, so the
core removes a new `Cargo.lock` after the check. It lists each removal in `check-outputs.jsonl` in the run's state
folder. See [check outputs](../../docs/contract.md#check-outputs).

If `adlc-next doctor` prints `cargo-target: warning`, the environment sets one Cargo target folder for every checkout.
Unset it, so runs do not wait for each other.

Test files match `testFiles` in [`pack.json`](pack.json): files under `tests/` and files named `tests.rs`.

An inline `#[cfg(test)]` module also counts as a test. `testModules` in [`pack.json`](pack.json) names it.

- At `test-first`, you may change a `#[cfg(test)] mod` with a body in a `.rs` file that already holds one. To add
  the first test module of a file, write the test under `tests/` instead.
- Only the exact `#[cfg(test)]` attribute on a module counts. A `#[path]` module does not.
- Do not change code outside the module at `test-first`. The core compares the tokens outside the module and refuses
  any change with `code-changed`.
- Later steps may change the module and the code around it. The gate comment names a test that changed after
  `test-first`.
- The core finds the module with the shipped grammar. If it cannot parse the file, it treats the whole file as code
  and says so.

The exact rules are in [inline test modules](../../docs/contract.md#inline-test-modules).
By default, the pack reads test results from exit codes only (`results: null`). A repository can opt in to per-test
results with `"test": { "results": { "rust": "junit" } }` in `.adlc/config.json`. Then `build` refuses when a test of
`test-first` did not run, or was skipped or filtered out.

With [cargo-nextest](https://nexte.st), set `test.command` to a repository script, for example `scripts/ci-test.sh`.
The script does three things:

1. It runs `cargo nextest run --profile ci`, where the `ci` profile in `.config/nextest.toml` sets `junit.path`.
2. It adds a `file` attribute to each `testsuite`. Nextest names the test binary, such as `shipping::passing`, not the
   file. The attribute holds the path from the repository top, such as `tests/passing.rs`.
3. It copies the result to the path in `ADLC_NEXT_TEST_RESULTS`.

The core reads a `file` attribute on a `testsuite`. [The contract](../../docs/contract.md#per-test-results-at-build)
has the exact rule.

### The compile check at `test-first`

At `test-first`, tests may call code that does not exist yet. So the pack allows some compiler errors in changed tests:
E0061, E0412, E0422, E0423, E0425, E0432, E0433, E0560, E0599 and E0609.

- Errors outside the changed tests wait for `static-checks`.
- The core still refuses `undeclared crate`, `unlinked crate` and E0308 (mismatched types).
- The allowed errors can hide a typo. E0432 and E0433 can hide one in a crate path. E0599 and E0609 can hide one on
  an existing type.
- The check compiles the code. It runs no linter. A repository lint check has no allow list and can refuse a test
  for code that does not exist yet.

The exact rules are in [contract 6](../../docs/contract.md#test-first-static-checks).

### Security lint

The `security-lint` check runs the rules in [`lint.json`](lint.json) with the embedded grammar.

- Errors on changed lines refuse the step. Advice goes to `<run dir>/lint.json` and the review packet.
- Common text rules run on every changed file. A repository cannot replace them.
- A repository can replace `rust/security-lint` in `.adlc/config.json`. The statement records the replacement.
- A replacement that compiles code can refuse a test for code not yet written. Lint replacements have no allow list.
- To allow one finding, add a reasoned `adlc-lint-ignore`. Reviewers see every ignore.
- Disable comments of other tools do not turn these checks off. Blanket disables are refused.

The [lint guide](../../crates/adlc-lint/README.md) gives the syntax and limits. The exact rules are in
[contract 11.3](../../docs/contract.md#113-lint-rules).

## Write tests during mutation

- Add or change tests in a test file that this run created at `test-first`, or in **new test files** that match
  `testFiles`. See [contract 6](../../docs/contract.md#mutation-tests-in-run-owned-files).
- Test files that were on the base stay unchanged.
- You cannot add an inline `#[cfg(test)]` module in this step, because implementation files are not writable.
- Mutation does not mutate the lines of an inline test module.
- Explain intentional survivors in `.adlc/changes/{folder}/mutation.json`.

## Mutation data

The [mutator crate](../../crates/adlc-mutator/README.md) loads the grammar and the mutation rules.

[`rules.json`](rules.json) holds these mutations:

- comparisons, boolean operators, arithmetic and compound assignments
- decimal integers, including integer suffixes
- return values and boolean literals
- removed `!`, negated conditions and removed early returns
- removed expression statements that end in `;`: assignments, compound assignments, calls, `?` and `.await`

When the test command is `cargo test`, each mutant runs only the tests that can link the mutated file:

- the package that holds the file,
- each tested package that depends on it.

The test command may pick packages with `-p`, `--package` or `--workspace`, and may use `--offline`, `--locked` or
`--frozen`. The narrow command runs only when `cargo tree` shows the same packages and features for both commands.
Otherwise the mutant runs the test command. [Related tests](../../docs/contract.md#mutation-related-tests) in the contract give
the rules.

The engine reparses each mutant. A mutant that does not compile is `unviable`, not killed. The outcomes are in
[contract 6](../../docs/contract.md#mutation-outcomes).

### The grammar

`rust.wasm` is the unchanged `tree-sitter-rust.wasm` asset from
[tree-sitter-rust v0.24.2](https://github.com/tree-sitter/tree-sitter-rust/releases/tag/v0.24.2).
Its MIT licence is in [LICENSE](LICENSE). Its SHA-256 is
`24c89bd9252255e4aebbcbd7d2d308bd92c86dd95a130fdc80efa49577b8d738`. Verify it from this folder:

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

The synthetic test repository is [`conformance/packs/rust/test-repo`](../../conformance/packs/rust/test-repo).
Scenarios copy it to scratch repositories. They never change the source fixture.

```sh
cargo test -p adlc-packs
cargo test -p adlc-conformance
```
