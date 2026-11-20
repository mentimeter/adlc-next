# TypeScript pack

The synthetic [test repository](../../conformance/packs/typescript/test-repo) has failing, passing, hollow and strong
tests. Node 24 runs them with built-in type stripping; no test-runner package is needed. Results use exit codes only.
This pack owns `.ts` and `.tsx`, not JavaScript. Both get mutants; the test repository runs only `.ts`.
Node's type stripping does not run `.tsx`, so TSX has grammar-selection and generation checks only.

## Tools

Install Node 24. In the test repository, run:

```sh
npm ci --ignore-scripts --no-audit --no-fund
node --test test/passing.test.ts test/strong.test.ts
node node_modules/typescript/bin/tsc --noEmit
```

Install TypeScript and `@types/node` as development dependencies in your repository and commit the lock file and a
`tsconfig.json`. The fixture pins TypeScript 5.9.3 and `@types/node` 24.19.2; its old lint dependency remains until #187.
The default type check covers the project, so it can check relationships across files. The syntax command adds `--noCheck`.

If doctor reports `pack-tools typescript: missing` or a step refuses with `setup`, install the repository's
development dependencies from its root (for example, `npm ci`). Missing tools do not spend a try. Tell the owner
if you cannot install them. The owner can reply `retry` after fixing setup if the run has handed over.

The built-in security lint runs [lint.json](lint.json) in process, using the embedded grammars; it needs no Node or
installed lint tool. It checks changed lines, not every pre-existing issue, and advice never fails the check.
Shared text rules also check every changed file, including files this pack does not own. They cannot be replaced.
adlc-lint ignores inline `oxlint-disable`/`eslint-disable` comments, which used to turn lint off for their lines or file, and lists them for reviewers.
Blanket disable comments are refused. To suppress a specific rule, use a reasoned `adlc-lint-ignore` as described in
the [lint guide](../../crates/adlc-lint/README.md#ignores). Every ignore goes to review. This is not a security audit;
the guide names the rules' syntactic limits.

The core starts commands without a shell; the package manager can use a shell to run a script.
`{files}` expands after splitting the command, with one argument per path,
including paths with spaces. Commands without `{files}` run once for the whole project.

## Repository settings

In a monorepo, define a root `package.json` script named `typecheck:affected` to check affected packages. The pack
prefers it at `test-first` and `static-checks` when its text and root package manager settings match the run's
base commit. Otherwise it uses the default type check. A `pnpm-lock.yaml` at the run's base selects
`pnpm run typecheck:affected`. Step instructions name a script, override or fallback when one applies.
Doctor lists every check and compares against `HEAD`.
Checking the script's text does not pin the files it reads. Security lint does not pick up a package script.

Set your test command and, if needed, replace either static check in `.adlc/config.json`:

```json
{
  "test": { "command": "node --test test/passing.test.ts test/strong.test.ts" },
  "staticChecks": {
    "typescript/typecheck": "pnpm run typecheck:affected"
  }
}
```

An explicit override takes precedence over a package script preference. Unknown override keys are refused.
The settings are frozen after `test-first`; choose the commands before that step.

## Mutation data

`typescript.wasm` and `tsx.wasm` are the unchanged `tree-sitter-typescript.wasm` and `tree-sitter-tsx.wasm`
assets from [tree-sitter-typescript v0.23.2](https://github.com/tree-sitter/tree-sitter-typescript/releases/tag/v0.23.2),
tag commit `f975a621f4e7f532fe322e13c4f79495e0a7b2e7`. Both grammars' MIT notice is in [LICENSE](LICENSE).
The manifest lists TSX first; the first matching grammar wins.

As with the [Rust pack](../rust/README.md), keep the upstream release bytes. This release has no published digest.
The recorded SHA-256 values are in [grammars.sha256](grammars.sha256); verify them from this folder:

```sh
shasum -a 256 -c grammars.sha256
```

Both assets were rebuilt byte-for-byte from the release's complete source archive using
[tree-sitter CLI v0.24.3](https://github.com/tree-sitter/tree-sitter/releases/tag/v0.24.3)
(`bdfe32402e85673bbc693216f0a6ef72c98bb665`) and Emscripten 3.1.64
(SDK build `fd61bacaf40131f74987e649a135f1dd559aff60`). The upstream release workflow used this Emscripten
version by default. The complete source archive's recorded SHA-256 is
`2d324af0616a692cc6fcaea35442a816decb2ef0d05242953cb1feb15a5dc72d`.
To repeat in an empty scratch folder with those tools installed:

```sh
curl -fLO https://github.com/tree-sitter/tree-sitter-typescript/releases/download/v0.23.2/tree-sitter-typescript.tar.xz
# The upstream archive is gzip despite its .xz name. It includes the generated parsers.
tar -xzf tree-sitter-typescript.tar.xz
tree-sitter build --wasm typescript
tree-sitter build --wasm tsx
curl -fL https://github.com/tree-sitter/tree-sitter-typescript/releases/download/v0.23.2/tree-sitter-typescript.wasm -o release-typescript.wasm
curl -fL https://github.com/tree-sitter/tree-sitter-typescript/releases/download/v0.23.2/tree-sitter-tsx.wasm -o release-tsx.wasm
cmp tree-sitter-typescript.wasm release-typescript.wasm
cmp tree-sitter-tsx.wasm release-tsx.wasm
```

Both comparisons passed. The pack tests check checksums and sandbox imports: no filesystem or network access.
To update, repeat this comparison, preserve the licence, record provenance and digests, then run the workspace tests.

[rules.json](rules.json) is data only: comparison and equality swaps, `&&`/`||`, `??` to `||`, arithmetic,
decimal integer ±1, booleans, return values, removed `!`, and early returns replaced by `;`.
The integer queries use a text predicate to skip floats, exponents, hex, binary, octal and bigint literals.
Integer and boolean rules match value expressions, not type literals such as `type Port = 8080`.
A changed `.d.ts` can still get mutants on runtime-looking declarations, such as an initializer;
declaration files are not excluded by their file name.
Every shipped query compiles on both grammars; grammar-specific queries must list `grammars`.

The engine reparses each mutant. The `??` rule replaces a whole binary expression with parenthesized `||`.
It skips targets containing more than one `??`, including across lines. A single-operator subexpression
inside a chain can still mutate, with parentheses keeping the remaining `??` valid at runtime.
The hollow fixture leaves survivors; the strong fixture must kill every mutant. During mutation, add stronger
tests in new test files, or explain intentional survivors in `.adlc/changes/{run}/mutation.json`.
