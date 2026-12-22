# TypeScript pack

The TypeScript pack lets the core check, lint and mutate TypeScript code. It owns `.ts` and `.tsx` files, not
JavaScript. [`pack.json`](pack.json) lists its commands and file globs. The contract rules for every pack are in
[contract 11.1](../../docs/contract.md#111-language-pack).

## Install the tools

Install Node 24. In your repository, add TypeScript and `@types/node` as development dependencies:

```sh
npm install --save-dev typescript @types/node
```

- Commit the lock file and a `tsconfig.json`.
- If `adlc-next doctor` reports `pack-tools typescript: missing`, install the development dependencies in the
  folder that the fix names. If it names none, use the repository root. For example, run `npm ci`.
- If a step refuses with `setup`, install the development dependencies in the folder that the next action names,
  then call done. A `setup` refusal does not spend a try.
- The type check and mutation run `syntaxCheck` from the nearest folder with a `package.json` that has TypeScript installed. So in a
  repository whose packages live in subfolders, run `npm ci` in the package folder. The
  [contract](../../docs/contract.md) states the rule under Tool setup.
- Some TypeScript builds install under the `typescript` name through a package alias, and ship the compiler under
  another file name, such as `bin/tsc6`. The pack's `setup.bins` entry then finds the compiler through the `bin` field
  of `node_modules/typescript/package.json`: the entry `tsc`, or else the only entry whose name starts with `tsc`. The
  reply names the file that runs. When two entries start with `tsc`, the step refuses with `setup`. Replace the
  command under `staticChecks` in `.adlc/config.json`, or install one compiler under the `typescript` name.
- If you cannot install the tools, tell the owner. After a handover, the owner can fix the setup and reply `retry`.

The security lint needs no Node and no lint tool. It runs inside the core.

## What the pack checks

| Step | Checks |
|---|---|
| `test-first` | The format check, the type check and the security lint on changed tests |
| `static-checks` | The format check, the type check and the security lint |
| `mutation` | The type check on the switched copy, the syntax check on the unmutated code, and on each mutant that fails the tests the classic way |

- The format check runs only when the repository root at the run base configures a formatter. The table below
  names each one. Without such a file, no format check runs, and the test-first brief does not ask to format tests.
- The default type check is `tsc --noEmit` on the whole project. So it can check relations across files.
- The syntax check adds `--noCheck`. So a type-only failure in a mutant still counts as killed.
- The core starts commands without a shell. The package manager can still use a shell to run a script.
- `{files}` expands to one argument per changed file. The rules are in
  [contract 11.1](../../docs/contract.md#static-checks).

### Format checks

| Check | Runs when the root has | Command |
|---|---|---|
| `biome-format` | `biome.json` or `biome.jsonc` | `node_modules/.bin/biome format --no-errors-on-unmatched --files-ignore-unknown=true {files}` |
| `oxfmt` | `.oxfmtrc.json` or `.oxfmtrc.jsonc` | `node_modules/.bin/oxfmt --check --no-error-on-unmatched-pattern {files}` |

- Install the formatter at the repository root as a development dependency.
- Each command checks only the changed files. The formatter skips a file that its ignore rules or `.gitignore`
  exclude.
- The pack has no Prettier check. To run another formatter, replace `typescript/biome-format` or `typescript/oxfmt`
  under `staticChecks` in `.adlc/config.json`.

## Repository settings

### A package script for the type check

Define a root `package.json` script for the type check. In a monorepo, `typecheck:affected` can check the affected
packages.

- At `test-first`, `build` and `static-checks`, an explicit override takes precedence over scripts.
- Otherwise, the pack chooses the first eligible script: `typecheck:affected`, then `typecheck`.
- Each script is eligible only when its text and the package manager settings match the run's base commit. If neither
  script is eligible, the pack uses the shipped type-check command.
- A `pnpm-lock.yaml` at the run's base selects `pnpm run <name>` for the chosen script.
- Step instructions name the script, override or fallback when one applies.
- `adlc-next doctor` lists every check and compares against `HEAD`.

The exact rules are in [contract 11.1](../../docs/contract.md#package-scripts).

### Overrides in `.adlc/config.json`

Set your test command and, if needed, replace any static check:

```json
{
  "test": { "command": "node --test test/passing.test.ts test/strong.test.ts" },
  "staticChecks": {
    "typescript/typecheck": "pnpm run typecheck:affected"
  }
}
```

- An override takes precedence over a package script.
- The core refuses unknown override keys.
- The run reads these settings from `.adlc/config.json` at the run base, or at `HEAD` when the base has no test
  command. Choose the commands before the run starts.

## Security lint

The `security-lint` check runs the rules in [`lint.json`](lint.json) with the embedded grammars.

- It checks changed lines, not every issue that was there before. Advice never fails the check.
- Shared text rules check every changed file, including files that this pack does not own. They cannot be replaced.
- Inline `oxlint-disable` and `eslint-disable` comments do not turn lint off for their lines or file. adlc-lint
  ignores them and lists them for reviewers.
- Blanket disable comments are refused.
- To allow one finding, add a reasoned `adlc-lint-ignore`. The
  [lint guide](../../crates/adlc-lint/README.md#ignores) gives the syntax. Every ignore goes to review.

This lint is not a security audit. The lint guide names the syntactic limits of the rules. The exact rules are in
[contract 11.3](../../docs/contract.md#113-lint-rules).

## Write tests during mutation

- Add or change tests in a test file that this run created at `test-first`, or in new test files. See
  [contract 6](../../docs/contract.md#mutation-tests-in-run-owned-files).
- Test files that were on the base stay unchanged.
- Or explain intentional survivors in `.adlc/changes/{folder}/mutation.json`.

## Mutation data

### The rules

[`rules.json`](rules.json) is data only. It holds these mutations:

- comparison and equality swaps, `&&` and `||` swaps, and `??` to `||`
- arithmetic, and decimal integer ±1
- booleans and return values
- removed `!`, and early returns replaced by `;`

Rule facts that the data cannot show:

- The integer queries use a text predicate. It skips floats, exponents, hex, binary, octal and bigint literals.
- Integer and boolean rules match value expressions. They do not match type literals such as `type Port = 8080`.
- A changed `.d.ts` file can still get mutants on runtime-looking declarations, such as an initializer.
- The `??` rule replaces a whole binary expression with a parenthesized `||`.
- The `??` rule skips a target that holds more than one `??`, also across lines.
- A subexpression with one `??` inside a chain can still mutate. The parentheses keep the other `??` valid.
- Every shipped query compiles on both grammars. A grammar-specific query must list `grammars`.

### Mutation with switches

For a `vitest run` or `jest` command, the pack writes every mutant of a change once into a private copy of the source.
Each mutant is behind a switch, and each test file is a unit. [`rules.json`](rules.json) holds the text of the switch.

- The copy is in the run's state folder. Its `node_modules` folders are links to yours, so your source files stay as
  they are.
- `tsc --noEmit` checks the copy before a test runs on it. A mutant that does not type-check behind its switch runs
  the classic way: the core writes it into your source, runs the tests and restores the source.
- A run of the whole command lists the test files. Then each test file runs alone once, to find the mutants that it
  reaches.
- A mutant then runs only the test files that reach it. A mutant that no test file reaches survives without a run.
- A kill needs a whole Vitest or Jest report that names the failed test file. That file must also fail alone with the
  switch on and pass alone with the switch off.
- The switch reads `node:fs` through `process.getBuiltinModule`, so a test that runs in a browser cannot use it. Then
  each mutant runs the classic way.
- [Switched build](../../docs/contract.md#mutation-switched-build) in the contract gives the rules.

### The grammars

`typescript.wasm` and `tsx.wasm` are the unchanged `tree-sitter-typescript.wasm` and `tree-sitter-tsx.wasm` assets
from [tree-sitter-typescript v0.23.2](https://github.com/tree-sitter/tree-sitter-typescript/releases/tag/v0.23.2).

- The tag commit is `f975a621f4e7f532fe322e13c4f79495e0a7b2e7`.
- The MIT notice of both grammars is in [LICENSE](LICENSE).
- The manifest lists TSX first. The first matching grammar wins.
- The pack tests check the checksums and the sandbox imports. The grammars get no filesystem or network access.

Keep the upstream release bytes, as the [Rust pack](../rust/README.md) does. This release has no published digest.
The recorded SHA-256 values are in [`grammars.sha256`](grammars.sha256). Verify them from this folder:

```sh
shasum -a 256 -c grammars.sha256
```

### Rebuild the grammars

Both assets rebuild byte for byte from the release's complete source archive. The build uses:

- [tree-sitter CLI v0.24.3](https://github.com/tree-sitter/tree-sitter/releases/tag/v0.24.3)
  (`bdfe32402e85673bbc693216f0a6ef72c98bb665`)
- Emscripten 3.1.64 (SDK build `fd61bacaf40131f74987e649a135f1dd559aff60`), the default of the upstream release
  workflow.

The source archive's SHA-256 is `2d324af0616a692cc6fcaea35442a816decb2ef0d05242953cb1feb15a5dc72d`.
To repeat the comparison, install those tools and run this in an empty scratch folder:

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

To update the grammars:

1. Repeat this comparison for the new release.
2. Keep the licence.
3. Record the provenance and the digests.
4. Run the workspace tests.

## Test it

The synthetic [test repository](../../conformance/packs/typescript/test-repo) has a failing, a passing, a hollow and a
strong test. The hollow test leaves survivors. The strong test must kill every mutant.

- Node 24 runs the tests with built-in type stripping. No test-runner package is needed.
- The test repository runs only `.ts` tests. Node's type stripping does not run `.tsx`.
- So TSX has grammar-selection and mutant-generation checks only.
- The fixture pins TypeScript 5.9.3 and `@types/node` 24.19.2.

In the test repository, run:

```sh
npm ci --ignore-scripts --no-audit --no-fund
node --test test/passing.test.ts test/strong.test.ts
node node_modules/typescript/bin/tsc --noEmit
```

Then run the pack scenarios from the repository root:

```sh
cargo test -p adlc-packs
```

## Per-test results

By default, `build` asks a plain `vitest run` or `jest` test command for its own results. The core adds the reporter
options to the command itself, so the repository sets nothing:

| Runner | Options that the core adds |
| --- | --- |
| vitest | `--reporter=default --reporter=json --outputFile=<file>` |
| jest | `--json --outputFile=<file>` |

- The command can run the runner directly, such as `npx vitest run`, or through a package script whose text is the
  runner command, such as `npm test` with `"test": "vitest run"`.
- `build` refuses when a `.test.` or `.spec.` file of `test-first` has no entry in the results, or when one of its
  tests was skipped, filtered out or failed. A test that is skipped, pending or todo is allowed only when that test file
  itself holds a skip or focus marker, such as `.skip`, `.only` or `.todo`.
- A command that sets `--reporter`, `--outputFile` or `--json` itself, and any other command form, keeps the exit code.
  The run then records the test files of `test-first` that it did not prove. The `tests` reviewer and the gate comment name them.

[The contract](../../docs/contract.md#runner-results-at-build) has the exact rule and its limits.

A repository can also opt in to per-test results with
`"test": { "results": { "typescript": "junit" } }` in `.adlc/config.json`. Then `build` refuses when a test of `test-first`
did not run, or was skipped or filtered out.

The core runs `test.command` without a shell, so write the reporter setting in a package script. The core sets
`ADLC_NEXT_TEST_RESULTS` to the file that the script must write. For example, with vitest:

```json
{ "scripts": { "test:ci": "vitest run --reporter=junit --outputFile.junit=$ADLC_NEXT_TEST_RESULTS" } }
```

Then set `test.command` to `pnpm test:ci`. With jest, use the `jest-junit` reporter. Set its `outputDirectory` and
`outputName` from the file name, and set `suiteNameTemplate` to `{filepath}`, so each suite names its test file.
[The contract](../../docs/contract.md#per-test-results-at-build) has the exact rule.
