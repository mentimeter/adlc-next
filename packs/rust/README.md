# Rust pack

The synthetic test repository lives in [`conformance/packs/rust/test-repo`](../../conformance/packs/rust/test-repo).
Scenarios copy it to scratch repositories; they never change the source fixture.
Test files match `testFiles` globs under `tests/`; inline test modules are not frozen here.
Grammar and mutation-rule loading belong to the mutator. Results use exit codes (`results: null`).

## Clippy at test-first

After the format check, `test-first` runs Clippy on the whole project before freezing changed tests.
It checks each diagnostic by its primary location. Errors outside the changed tests are left to `static-checks`.

The pack allows E0061, E0412, E0422, E0423, E0425, E0432, E0433, E0560, E0599 and E0609 so tests can call
code you have not written yet. Diagnostics that say `undeclared crate` or `unlinked crate` are still refused.
E0432 and E0433 can hide a typo in an external crate path; E0599 and E0609 can hide a typo on an existing type.
Mismatched types (E0308) and Clippy lint errors in changed tests are refused. The final `static-checks` has no allow list.

## Security lint

The `security-lint` static check runs [lint.json](lint.json) in process with the embedded grammar. No extra lint tool
is needed. It also runs on changed tests at `test-first`, before freezing. Errors on changed lines refuse the step;
advice goes into the diagnostic `<run dir>/lint.json` and the review packet without failing the step. Common text
rules run on every changed file and cannot be replaced.
A repository replacement for `rust/security-lint` skips only this pack's rules and is recorded in the statement.
At `test-first`, the replacement command runs for the changed tests, and the common rules still run in process.
A replacement that compiles code can refuse a test for code not yet written: lint replacements have no allow list.
Use a reasoned `adlc-lint-ignore` for a specific exception; every ignore is listed for reviewers. Other tools'
disable comments do not suppress these checks, and blanket disables are refused. See the
[lint guide](../../crates/adlc-lint/README.md) for syntax and limits.

## Mutation data

`rust.wasm` is the unchanged `tree-sitter-rust.wasm` asset from
[tree-sitter-rust v0.24.2](https://github.com/tree-sitter/tree-sitter-rust/releases/tag/v0.24.2).
Its MIT licence is in [LICENSE](LICENSE). Verify it with
`shasum -a 256 -c grammars.sha256` from this folder.
The SHA-256 is `24c89bd9252255e4aebbcbd7d2d308bd92c86dd95a130fdc80efa49577b8d738`.

To update, download a release asset, verify its published provenance and checksum,
record the version and checksum here and in `grammars.sha256`, and run the workspace
tests. Keep the grammar licence alongside it.

`rules.json` holds comparisons, boolean operators, arithmetic and compound assignments,
decimal integers (including integer suffixes), return values, boolean literals,
removed `!`, negated conditions and removed early returns. The engine reparses each
mutant; compiler errors count as killed mutants when the test command fails.

During `mutation`, strengthen tests in **new test files** under `testFiles`.
Frozen files stay frozen. Inline `#[cfg(test)]` modules cannot be added in this step
because implementation files are not writable. Explain intentional survivors in
`.adlc/changes/{run}/mutation.json`.
