# Notice

## ADLC

`adlc-next` applies the ideas of the Agentic Development Lifecycle (ADLC), described at
[agenticlifecycle.ai](https://www.agenticlifecycle.ai/).

This project is inspired by, and in parts derived from, [ADLC](https://github.com/voodootikigod/adlc) by Chris
Williams, which is released under the MIT License. Where code or text from that project is used, its copyright and
licence notice are kept with it.

## Grammars

- The TypeScript and TSX WebAssembly grammars come from tree-sitter-typescript v0.23.2. Their MIT notice is in
  [`packs/typescript/LICENSE`](packs/typescript/LICENSE).
- The Rust WebAssembly grammar comes from tree-sitter-rust v0.24.2. Its MIT notice is in
  [`packs/rust/LICENSE`](packs/rust/LICENSE).
- The Go WebAssembly grammar comes from tree-sitter-go v0.25.0. Its MIT notice is in
  [`packs/go/LICENSE`](packs/go/LICENSE).

## Runtime

The grammar sandbox runs WebAssembly with [wasmtime](https://github.com/bytecodealliance/wasmtime) and compiles it with
[cranelift](https://github.com/bytecodealliance/wasmtime/tree/main/cranelift). The Bytecode Alliance develops both
projects. They are licensed under `Apache-2.0 WITH LLVM-exception`. The
[licence text](https://github.com/bytecodealliance/wasmtime/blob/main/LICENSE) is in the upstream repository.

## Brand

The Mentimeter name, the Mentimeter symbol in [apps/site/src/assets](apps/site/src/assets) and
[apps/site/public](apps/site/public), and Mentimeter's fonts are trademarks and property of Mentimeter AB. The MIT
License of this repository does not cover them.

The marks of Anthropic, OpenAI, Google and DeepSeek in [makers.ts](apps/site/src/components/makers.ts) come from
[lobehub/icons](https://github.com/lobehub/lobe-icons) under the MIT License. They are trademarks of their owners.
