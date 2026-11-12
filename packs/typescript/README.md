# TypeScript pack

The synthetic [test repository](../../conformance/packs/typescript/test-repo) has failing, passing, hollow and strong
tests. Node 24 runs them with built-in type stripping; no test-runner package is needed. Results use exit codes only.
This pack owns `.ts` and `.tsx`, not JavaScript. Grammars and mutation rules come later.

## Tools

Install Node 24. In the test repository, run:

```sh
npm ci --ignore-scripts --no-audit --no-fund
node --test test/passing.test.ts test/strong.test.ts
node node_modules/typescript/bin/tsc --noEmit
```

The fixture pins TypeScript 5.9.3 (the JavaScript compiler), `@types/node` 24.19.2 and oxlint 1.93.0 in its lock file.
In your repository, install these tools as development dependencies and commit the lock file and a `tsconfig.json`.
The type check covers the project, so it can check relationships across files. The syntax command adds `--noCheck`.

The minimal security lint denies `no-eval` and `no-new-func`. It is not a security audit. It checks only this pack's
changed files that still exist. Commands never run through a shell; `{files}` expands after splitting the command,
with one argument per path, including paths with spaces. Commands without `{files}` run once for the whole project.
Inline `oxlint-disable`/`eslint-disable` comments turn lint off for their lines or file, so reviewers must look for them.

## Repository settings

Set your test command and, if needed, replace either static command in `.adlc/config.json`:

```json
{
  "test": { "command": "node --test test/passing.test.ts test/strong.test.ts" },
  "staticChecks": {
    "typescript/typecheck": "node node_modules/typescript/bin/tsc --noEmit",
    "typescript/security-lint": "node scripts/security-lint.mjs {files}"
  }
}
```

Use your own lint script for repository-specific rules or a different tool. Unknown override keys are refused.
The settings are frozen after `test-first`; choose the commands before that step.

[LICENSE](LICENSE) preserves the [tree-sitter TypeScript grammar's MIT license](https://github.com/tree-sitter/tree-sitter-typescript/blob/master/LICENSE)
for the grammar planned for this pack; no grammar is bundled yet.
