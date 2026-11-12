# Generic mutator

Loads sandboxed WebAssembly grammars and data-only query rules. The caller chooses
files and changed lines, supplies a test runner, and owns workflow policy.

The runtime is pinned to tree-sitter 0.25.10. Version 0.27.2's Wasmtime 48
dependency requires a newer compiler than this workspace's pinned toolchain.
