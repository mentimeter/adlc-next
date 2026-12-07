# Generic mutator

This crate generates and runs mutants for any language pack. It loads sandboxed WebAssembly grammars and data-only
query rules. It knows no language itself.

## Use it

1. Load the pack's grammars and its `rules.json` text with `Mutator::load`.
2. Pass the files and their changed lines to `generate`. It also returns `code_lines`: the selected lines that hold
   executable code, as the rules' optional `code` query captures it. Changed code with no mutant is a gap that the
   caller reports.
3. Call `run` with the mutants and a `Runner` that runs the tests. It applies each mutant, then restores the source.
4. After a crash, call `recover` to restore the file that a mutant left changed.

The caller chooses the files and changed lines, supplies the test runner and owns the workflow policy. In this
repository, [`adlc-packs`](../adlc-packs) is the caller.

## Facts for contributors

- The crate holds no language-specific code. [`tests/it/language_free.rs`](tests/it/language_free.rs) enforces this.
- [`Cargo.toml`](Cargo.toml) pins tree-sitter to an exact version. Version 0.27.2 needs Wasmtime 48. Wasmtime 48
  needs a newer compiler than the toolchain in [`rust-toolchain.toml`](../../rust-toolchain.toml).

## Test it

```sh
cargo test -p adlc-mutator
```

The rules for grammars and mutation rules are in
[contract 11.1](../../docs/contract.md#grammars-and-mutation-rules). The outcomes are in
[contract 6](../../docs/contract.md#mutation-outcomes).
