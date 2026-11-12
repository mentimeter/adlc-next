# Rust pack

The synthetic test repository lives in [`conformance/packs/rust/test-repo`](../../conformance/packs/rust/test-repo).
Scenarios copy it to scratch repositories; they never change the source fixture.
Test files match `testFiles` globs under `tests/`; inline test modules are not frozen here.
Grammar and mutation-rule loading belong to the mutator. Results use exit codes (`results: null`).
