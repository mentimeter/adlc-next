# Configuration

`adlc-next` reads settings from three levels. A policy can lock a personal setting, so that `adlc-next settings set`
refuses to change it. Runs do not read locks.

| Level | Where | Who sets it |
|---|---|---|
| Organisation policy | A JSON file that `policy` in the repository settings names | The organisation |
| Repository settings | `.adlc/config.json`, committed to the repository | The team |
| Personal settings | `~/.config/adlc/settings.json` | Each person |

This page lists the settings that people change most. [Contract §12](contract.md#12-settings-and-policy) lists
every setting, with its exact rules.

## Repository settings

`adlc-next init` creates `.adlc/config.json` with the `signing`, `test` and `packs` sections. It writes top-level keys in the order `gate`, `signing`, `models`, `test`, `packs`, `humanGates`, `repositoryChecks`, then other keys in their current order. It writes no `models` section, so the built-in model defaults apply.
Commit the file before you start a run.

> `.adlc/config.json` is a **trust root**. A change to it during a run adds checks and needs plan approval.
> The dashboard repository settings page sends a request that changes only this file. That request takes the
> minimal path, and a person reviews the pull request. The gate always reads it from the base branch, never from the
> change under review.

### Test command

```json
{
  "test": {
    "command": "npm test",
    "scopes": [
      {
        "name": "core",
        "paths": ["packages/core/**"],
        "command": "npm test --workspace packages/core",
        "dependents": ["api"]
      },
      { "name": "api", "paths": ["packages/api/**"], "command": "npm test --workspace packages/api" }
    ]
  }
}
```

- `test.command` runs the whole test suite.
- `test.gitConfig` is optional. `"isolated"` (the default) runs each test command without the Git config of the user
  and of the system. `"user"` lets each test command read the user's Git config. The head run and the base run use
  the same value. The run reads it from the base branch only.
  [The contract](contract.md#the-git-config-of-test-commands) has the exact rule.
- `test.scopes` is optional. When scopes cover every changed file, the run uses their commands in turn, each once.
  This includes two scopes that each cover every changed file. Otherwise it uses `test.command`.
  [The contract](contract.md#scoped-test-commands) has the exact rule.
- A scope path can hold `{name}` once, as a whole path segment, such as
  `{"paths": ["components/{name}/**"], "command": "bundle exec rspec components/{name}/spec"}`. The run then
  puts the folder name of each changed file in place of `{name}` in the command. One scope replaces one scope per
  folder. [The contract](contract.md#templated-scopes) has the exact rule.
- A change to `.adlc/config.json` runs `test.command` only when it changes `test.command`, `test.results`,
  `test.dataFiles` or `test.gitConfig`. Other config changes, such as a new scope, select no test command.
- A scope can have a `name`. A scope can list in `dependents` the names of other scopes whose tests depend on it.
  After a review fix, the quick test rerun then also runs those scopes, and their dependents in turn.
  [The contract](contract.md#repository-test-settings) has the exact rule.
- ADLC runs commands without a shell. Shell characters such as `|`, `&`, `;` and `>` are refused.
- `test.results` is optional. It turns on per-test results for a shipped pack, for example
  `"results": { "typescript": "junit" }`. The value is `"junit"`, `"tap"` or `"libtest-json"`. The test command then
  writes results in that format to the file that
  `ADLC_NEXT_TEST_RESULTS` names, and `build` refuses when a test of `test-first` has no passing case there. Each pack README
  shows a reporter setup, and [the contract](contract.md#per-test-results-at-build) has the exact rule.
- Without `test.results`, `build` asks a plain `vitest run` or `jest` command for its own results. It adds the
  reporter options itself and refuses when a test file of `test-first` did not run. For any other command, `build` trusts the
  exit code and records the tests of `test-first` that it did not prove.
  [The contract](contract.md#runner-results-at-build) has the exact rule.

- `test.dataFiles` is optional. It lists globs of data files that tests read, such as
  `"dataFiles": ["conformance/vectors/**/*.jsonl"]`. `test-first` may write them, and they count as tests.
  A glob starts with a named folder and ends with a data file extension. It cannot cover code, scripts, build config
  or trust roots. A schema or a protected file that a test needs is not test data: the builder adds it at `build`.
  The run reads the list from the base branch only.
  [The contract](contract.md#test-data-files) has the exact rule.
- `test.files` is optional. It lists globs of the repository's own test files that no language pack names, such as
  `"files": ["**/*_test.ts"]`. `test-first` may write them, and they count as tests everywhere: at `test-first`, at
  `build`, in mutation and in the plan check. A glob ends with an extension that a pack owns and names a test word,
  so `**/*.ts` is refused. The run reads the list from the base branch only.
  [The contract](contract.md#repository-test-files) has the exact rule.
- `test.budgetSeconds` is optional. It is the time limit, in seconds, that the commands of one step check share,
  such as `build`. The value is a whole number from 300 to 3600. The default is 1500.
  The run reads it from the base branch only, so a change cannot raise its own limit.
  [The contract](contract.md#time-limits-for-start-and-done) has the exact rule.
- `test.onFailure` is optional. It sets what a failed test or check after plan approval does. `"flag"` is the
  default: the run records the failure as `fail`, tells the owner once, and goes on to the pull request. The gate
  stays red and CI decides. `"ask"` keeps every owner question. The run reads it from the run base only.
  [The contract](contract.md#repository-test-settings) has the exact rule.
- `test.ownerAfterSeconds` is optional. It is the time, in seconds, that failed `build` checks may add up to. With
  `test.onFailure: "flag"`, it is when ADLC flags the failure and goes on. With `"ask"`, it is when ADLC asks
  the owner. The value is a whole number from 0 to 7200. The default is the step budget.
  The run reads it from the base branch only, so a change cannot raise its own limit.
  [The contract](contract.md#build-failure-the-owner-after-the-time-limit) has the exact rule.
- `test.knownBaseFailures` is optional. It sets what `build` and the exported base check do when every failed test is
  a known base failure that the base passes or fails with other lines in the current check. `"warn"` is the default:
  the run goes on with a warning record, the same as `test.onFailure: "flag"`. `"ask"` keeps the earlier refusal or
  owner question, the same as `test.onFailure: "ask"`. If both keys are set, they must agree. The run reads them from
  the run base only. [The contract](contract.md#repository-test-settings) has the exact rule.
- `test.broadTests` is optional. With `"ci"`, `build` runs only the test targets of the changed tests and the
  done-when checks, and leaves the broad tests to CI. It needs `test.ciChecks`, the names of the CI checks that run
  the broad tests, such as `"ciChecks": ["tests (ubuntu-latest)"]`. The run's statements record them. The gate
  reads the names from the base branch and requires each check to pass on the certified commit. The default,
  `"local"`, runs the test commands as configured.
  With `"ci"`, `test.ciOnlyPaths` can list globs of files that CI tests, such as `[".github/**", "Gemfile.lock"]`.
  A changed file that matches and that no `test.scopes` entry covers selects no local test command, and the run's
  evidence names it. A `test.scopes` entry takes precedence over a matching CI-only glob. Mutation gives a CI-only
  file no mutants and lists it under `skipped` with reason `ci only`. Changed tests and test data still run. `doctor`
  does not count a file that a glob matches as uncovered by `test.scopes`.
  When `adlc-next init` adds `test` and finds a CI job that runs the tests on each pull request, it sets both keys.
  `adlc-next doctor` suggests them later, and reports a check name that no workflow job produces.
  [The contract](contract.md#broad-tests-in-ci) and [the gate rule](contract.md#broad-tests-in-ci-at-the-gate) have
  the exact rules.
- `test.selection` is optional. It sets how `build` picks its test commands.
  - `"auto"`, the default: `build` runs the related tests (see `"related"`) only when ADLC picks them itself and
    they can save time. It never asks an agent. It runs the configured commands instead when:
    - `test.broadTests` is `"ci"`;
    - a configured command is an affected-style runner, such as a Turbo task, an Nx task or `vitest --changed`.
      ADLC reads the command that a package script runs, not the name of the script;
    - ADLC cannot pick the related tests itself, for example after a change to `Cargo.toml` or a docs-only
      change;
    - the related tests are all the tests of the configured commands. Mutation still uses the related tests;
    - the related tests need more than 4 commands;
    - selecting the related tests takes longer than 1 s.
    ADLC checks the config and command reasons before it does any selection work, and stops selection at 1 s.
    The statement and the run report name the result and the reason.
  - `"configured"`: `build` runs the test commands above.
  - `"related"`: `build` runs only the tests that relate to the change:
    - When the change touches only tests, ADLC limits the configured commands to those test files itself.
    - When the change touches only Rust files, ADLC runs the changed packages and the tested packages that depend
      on them. These are the tests of the configured commands that link the change, run a program built from it, or name a
      changed file by its path.
    - When the change touches TypeScript files, ADLC runs the tests that Vitest or Jest relates to them.
    - When the change touches Python files of a `uv` workspace, ADLC runs pytest without the members that the
      change cannot reach. When the change reaches every member, the whole command runs.
    - Otherwise an agent reads the change and returns a plan of test commands, each with a reason. This asks you
      nothing and spends no try.
    - `build` never falls back to the whole test suite, except that pytest runs the whole configured command when every
      workspace member can reach the change or ADLC cannot read the members. A failed selected test is a real
      failure, with no rerun.
    - The statement and the run record keep each selected command with its reason. The run report says how many
      commands ADLC could not verify and how many ran zero tests.
  - Each `build` check decides again for its own change. Mutation and the quick test reruns after a review fix use the
    related tests of the last passing `build` check, when it kept them.
  - The run reads the setting from the base branch only.
  [The contract](contract.md#automatic-test-selection) has the exact rule.

If a run needs tests and no command is set, it asks you for one before you approve the plan.

An open run picks up a change to these settings on the base branch, apart from `test.dataFiles` and `test.files`. Merge the change and
fetch, and the run's next check uses it, with no question and no new approval. Its reply says so.
[The contract](contract.md#the-runs-config) has the exact rule.

### Signing

```json
{ "signing": { "mode": "git", "emailDomain": "example.com" } }
```

- `emailDomain` is the domain of the email that signs your commits, in lowercase.
- The gate accepts a signature only when GitHub verifies it and its email is in this domain.
- GitHub `noreply` domains are not accepted.

### Static checks

Each language pack has default type-check or compile commands, and its security lint when it has one. The packs name
no linter. Only the Go pack names a formatter: `gofmt`. The Python pack's `python/mypy` check also runs at `test-first` on its configured scope;
see the [Python pack](../packs/python/README.md#static-checks). You can replace a pack static check:

```json
{ "staticChecks": { "typescript/typecheck": "pnpm run typecheck:affected" } }
```

An explicit `staticChecks` entry takes precedence over package scripts. Otherwise, the TypeScript pack chooses the
first eligible root `package.json` script: `typecheck:affected`, then `typecheck`. A script is eligible when its text
and the package manager settings match the run's base commit.

If neither script is eligible, the pack uses its shipped type-check command. A `staticChecks` override changes only the
command: the check keeps its key, format kind, `covers` relations and `coversSyntaxCheck`. [The contract](contract.md#package-scripts)
has the exact rules.

A `staticChecks` key for a pack check that moved to a repository check is refused. The error names the move and the
`kind` to use: `rust/format`, `rust/clippy`, `ruby/rubocop`, `python/ruff-format` and `python/ruff-check`.

### Repository checks

A repository can add checks of its own, such as a CODEOWNERS validator. They run at `static-checks` and fail like
the pack checks:

```json
{ "repositoryChecks": [
    { "name": "owners", "command": "node scripts/check-owners.js", "paths": [".github/CODEOWNERS", "docs/**"] } ] }
```

- `name` uses ASCII letters, digits, `-` and `_`. The check's key is `repository/<name>`.
- `paths` is optional. Then the check runs only when a changed file matches one of the globs. Without `paths`, it
  runs for every change.
- `covers` is optional. It is a nonempty list of check keys that this check also covers, such as `["rust/check"]`.
  A covered check is skipped when the covering check runs in the same step, checks every file it would check and, at
  `test-first`, judges at least as strictly. Keys name a built-in pack check or a `repository/<name>` check. No check
  can cover itself, repeat a key, cover a lint check or make a cover cycle. A format check can cover only a format
  check. See [checks that cover other checks](contract.md#checks-that-cover-other-checks).
- `{files}` in the command expands to the matching changed files.
- Each entry accepts only `name`, `command`, `paths`, `kind` and `covers`. ADLC refuses an unknown field.
- A run reads the list from the base branch. An open run picks up a change to the list at its next check
  ([the run's config](contract.md#the-runs-config)).
- `adlc-next doctor` prints one `covers:` line for each covers relation among the checks that run. It prints a
  `covers: warning:` line when a pack check with `compilesLike` and a whole-project repository check compile the same
  code and neither covers the other. For Rust, add `"covers": ["rust/check"]` to a whole-project Clippy check. A
  check narrowed to a package or path gets no warning. Doctor also prints one
  `kept-builds:` line for each kept build folder in the system temporary folder, with the `switched` and `base`
  sizes. A `kept-builds:` line that ends with `; checkout gone, removed at next mutation call` names a folder that
  the next mutation call removes.

`kind` is optional. It tells ADLC that the check runs the repository's formatter or linter, whatever the tool is:

```json
{ "repositoryChecks": [
    { "name": "format", "kind": "format", "command": "npx prettier --check {files}", "paths": ["**/*.ts"] },
    { "name": "lint", "kind": "lint", "command": "npx eslint {files}", "paths": ["**/*.ts"] } ] }
```

The built-in packs name no linter, and no formatter except `gofmt` in the Go pack. Add them as repository checks. These examples use Rust, Ruby and
Python tools:

```json
{ "repositoryChecks": [
    { "name": "format", "kind": "format", "command": "rustfmt --check --edition 2024 {files}", "paths": ["**/*.rs"] },
    { "name": "clippy", "command": "cargo clippy --offline --all-targets -- -D warnings", "covers": ["rust/check"], "paths": ["**/*.rs", "**/Cargo.toml", "Cargo.lock"] } ] }
```

Clippy has no `kind`: it compiles the code, so at `test-first` it would refuse a new test that calls code that does not
exist yet. Without `kind`, it runs only at `static-checks`. `covers` tells ADLC that this check replaces the pack's
`rust/check`, so the two do not both compile the code.

```json
{ "repositoryChecks": [
    { "name": "rubocop", "kind": "lint", "command": "bundle exec rubocop --force-exclusion {files}", "paths": ["**/*.rb"] } ] }
```

```json
{ "repositoryChecks": [
    { "name": "ruff-format", "kind": "format", "command": "ruff format --check {files}", "paths": ["**/*.py"] },
    { "name": "ruff-check", "kind": "lint", "command": "ruff check {files}", "paths": ["**/*.py"] } ] }
```

A Python repository that uses `uv` can use `uv run --locked ruff format --check {files}` and `uv run --locked ruff
check {files}`.

| `kind` | What it adds |
| --- | --- |
| `"format"` | The check also runs at `test-first`, before the test command, on the changed test files that `paths` matches. A test file that its output names is refused as unformatted. The `test-first` brief asks the agent to format the test files before it commits them. |
| `"lint"` | The check also runs at `test-first`, after the pack checks, on the changed test files that `paths` matches. A test file that its output names is refused. |

- A check without `kind` runs only at `static-checks`. Any other value of `kind` is refused.
- `adlc-next init` proposes format and lint checks from your CI workflows, `package.json` scripts, `Makefile`,
  `justfile` and `Rakefile`. It tests each format check by running it on a copy of a tracked file, and tests each
  `{files}` check on a tracked file the tool may ignore. When that test fails, it proposes the repository's own
  script without `{files}`. Run `adlc-next init --apply-proposals` to write the proposals. See
  [the contract](contract.md#repository-check-proposals).
- `adlc-next doctor` warns for each configured check that uses `{files}` without `paths`. Add `paths`, or run the
  repository's script on the whole tree without `{files}`.
- For a CI step that `init` cannot sort, `init` asks the agent to propose entries. The agent passes its answer with
  `adlc-next init --agent-checks <file>`, and `init` checks each entry before it proposes it.
- At `test-first`, a check whose program is missing does not refuse the step. `static-checks` reports it.
- `doctor` and `init` run each format check on a sample run document in `.adlc/changes/`. When the output names it,
  they print a `formatter: note:` line: the formatter can rewrite an approved `spec.md`. Keep `.adlc/changes/` out
  of the check with `paths` or with the formatter's own ignore list. See
  [the contract](contract.md#formatters-and-run-documents).

#### A Deno repository

A `deno.json` or `deno.jsonc` file at the repository root sets the TypeScript pack aside. The pack's type check,
tool setup and test runner forms then do not run, and mutation skips its files. The security lint still runs.
[The contract](contract.md#packs-that-step-aside) has the exact rule.

Declare the repository's own checks instead. For example:

```json
{ "test": { "command": "deno test --allow-read", "files": ["**/*_test.ts", "**/*_test.tsx"] },
  "repositoryChecks": [
    { "name": "format", "kind": "format", "command": "deno fmt --check {files}", "paths": ["**/*.ts", "**/*.tsx"] },
    { "name": "lint", "kind": "lint", "command": "deno lint {files}", "paths": ["**/*.ts", "**/*.tsx"] },
    { "name": "types", "command": "deno check {files}", "paths": ["**/*.ts", "**/*.tsx"] } ] }
```

- `adlc-next init` proposes format and lint checks from your CI workflows, as for any repository. It finds no test
  command in `deno.json`, so set `test.command` yourself.
- `test.files` names the Deno test files, such as `math_test.ts`. Without it, ADLC treats them as source.
- `adlc-next doctor` and `init` print a `typescript: note:` line while the config has no format or lint check. The note
  also names `test.files` while the config has no such globs.

When a static check fails, ADLC runs it on the base branch too. When it fails there in the same way, the run
asks you instead of the agent. The agent cannot fix a failure that the change did not cause. See
[the contract](contract.md#static-checks-that-failed-on-the-base).

### Rule packs

A rule pack is a set of checks or review prose that the repository turns on. `init` writes the recommended set,
which holds every built-in rule pack that is not opt-in:

```json
{ "packs": { "use": ["accessibility", "rust-lint", "typescript-lint"] } }
```

- A repository without `packs` gets the same set.
- A run reads `packs` from the base branch. A change to the list applies only to later runs.
- The certificate names each active pack and the digest of its data.
- Leave a pack out of `use` to turn it off. Its lint rules do not run, and reviewers do not get its prose.
- Turn off one lint rule with `off` and a reason:

  ```json
  { "packs": { "use": ["accessibility", "rust-lint", "typescript-lint"],
      "off": [{ "rule": "typescript-lint/sql-all-columns", "reason": "Our generated SQL layer pins every selected column" }] } }
  ```

- The certificate records each rule that is off, with its reason. The review packet shows it to reviewers.
- An organisation policy can lock a pack on. A locked pack cannot be left out, and none of its rules can be off.
- The lint core is not a pack, so it is always on. It checks secrets, disable comments, ignores without a reason
  and workflow files. With `"use": []`, every changed file still gets these checks.
  [Contract §11.3](contract.md#lint-core) lists ADLC.
- [Contract §11.2](contract.md#112-rule-pack) has the exact rules.

#### Proof files in an external practice

An [external pack](contract.md#external-rule-packs) can declare a practice with `files` and `plan`. Its `files.paths`
globs name proof files that need records when the practice's signal is raised.

At `plan`, ADLC checks the paths that the spec names against those records, before the owner approves them. It
checks the changed files again at build.

- For a file that needs approval but has no measurement target of its own, use a `create`, `update` or `delete` record
  with its `path` and no `target`. The record still needs the fields required for its action. ADLC checks the file
  change, but the record adds no measurement target and does not cover an inventory item.
- Use `files.registries` for scaffolding that can change without its own record, such as wiring files or unit tests of
  evaluation code. A registry also exempts inventory items with a path in it. Keep files that need individual approval
  out of these globs.
- A record can still name a registry file or item. Once approved, a change to any record needs approval again.

See [proof files and the inventory](contract.md#proof-files-and-the-inventory) for the full rules.

#### Storybook practice

Storybook checks are the `storybook` practice, an external pack that your repository holds. It checks that each
changed component has a story, and that the stories build and pass their tests. Run `adlc-next init
--apply-proposals` in a repository with a `.storybook/` folder. It writes the pack to `.adlc-packs/storybook` and lists
it in `packs.external`:

```json
{
  "packs": {
    "use": ["accessibility", "rust-lint", "typescript-lint"],
    "external": [{ "id": "storybook", "path": ".adlc-packs/storybook" }]
  }
}
```

- Set the commands in `.adlc-packs/storybook/settings.json`: `build` is the story build, and `test` is optional.
- `exclude`, `stories` and `tests` in that file, and the globs in `pack.json`, replace the default globs. A story sits
  next to its component, such as `Button.stories.tsx` next to `Button.tsx`.
- Keep the build output in a folder that Git ignores.
- An older config that names `storybook` in `packs.use`, or has `packs.storybook`, is refused. `init
  --apply-proposals` moves it. Commit the result to the base branch without adlc-next.
- [Contract §11.2, "The storybook practice"](contract.md#the-storybook-practice) has the exact rules.

#### Visual-check pack

The `visual-check` pack is opt-in too. It compares screenshots of the run base and of the change. Its commands capture
the screenshots as PNG files; ADLC compares the pixels and stores the files as evidence. Add it to `use`:

```json
{
  "packs": {
    "use": ["accessibility", "rust-lint", "typescript-lint", "visual-check"],
    "visual-check": {
      "preview": { "command": "npm run capture-pages", "pages": ["/", "/settings"] },
      "retakes": 3,
      "tolerance": { "pixels": 0, "channel": 0 }
    }
  }
}
```

- `stories` captures Storybook stories. `storyGlobs`, `componentGlobs` and `componentExclude` replace the default
  globs that tell which changed files have a story.
- `preview` captures pages of a running preview. `masks` hides animated areas from the comparison.
- A shot that differs between its own retakes is flaky. It gives a warning, not a failure.
- When no capture applies, the run records that the check did not run, with the reason. It asks no person.
- When a capture applies but fails, the run asks the owner: `retry`, `continue` without the check, or `stop`.
- ADLC runs the command for the run base and for the change, once for each retake. It sets the variables in the
  table below.
- The pull request description links the images of each changed shot.
- [Contract §11.2, "Visual-check pack"](contract.md#visual-check-pack) has the exact rules.

ADLC sets these variables for each capture command. You do not set them.

| Variable | Value | Default |
|---|---|---|
| `ADLC_VISUAL_SIDE` | `base` for the run base, `head` for the change. | Always set. |
| `ADLC_VISUAL_RETAKE` | The retake number, from 1 to `retakes`. | Always set. |
| `ADLC_VISUAL_URL` | The `preview.url` setting. | Not set for a `stories` capture, or when `preview.url` is not set. |
| `ADLC_VISUAL_OUT` | An empty folder outside the checkout, for the `<shot>.png` files. | Always set. |
| `ADLC_VISUAL_TARGETS` | A file with one story file or page on each line. | Always set. |

### Signals

You can add paths to the `sensitive-code` and `trust-root-change` signals. You cannot remove built-in paths.

```json
{
  "signals": {
    "sensitive-code": { "paths": ["src/auth/**"] },
    "trust-root-change": { "paths": ["deploy/**"] },
    "wide-change": { "lines": 300, "files": 15, "modules": 2 },
    "scope-scan": { "files": 200 }
  }
}
```

The `wide-change` limits can only be lower than the built-in defaults in [contract §5](contract.md#wide-change).

At `plan`, a folder or glob entry of the plan's `scope` expands to the files that the run base tracks under it. The
expanded files can raise signals before the approval, so a build that edits them does not ask again.
`scope-scan.files` is the most files that one entry can expand to. The default is 200. An entry with more files raises
nothing at `plan`. See [when signals are computed](contract.md#when-signals-are-computed).

A **level floor** gives a path at least a run level. For example, this floor makes each run that changes a migration
`deep`:

```json
{
  "signals": {
    "levels": { "floors": [{ "paths": ["db/migrations/**"], "level": "deep" }] }
  }
}
```

- `level` is `light`, `full` or `deep`. A floor only raises a level. It never lowers it.
- Only the floors of the run base apply, so a branch cannot change its own level.
- The level line names the rule, such as ``deep (repo rule: `db/migrations/**`)``. See
  [level floors](contract.md#level-floors).

A **level limit** sets the size that keeps a run at a level. For example, this docs-heavy repository lets a `light` run
change up to 100 lines, and lets a change touch 30 files before it raises `wide-change`:

```json
{
  "signals": {
    "levels": { "limits": { "light": { "lines": 100 }, "wide-change": { "files": 30 } } }
  }
}
```

- Each value can be lower or higher than the built-in limit, up to a fixed bound: 150 for `light.lines`, 1000 for
  `wide-change.lines`, 30 for `wide-change.files` and 5 for `wide-change.modules`.
- Only the limits of the run base apply, so a branch cannot loosen its own level.
- When a looser limit keeps a run at its level, the level line names it, such as
  ``light (repo rule: `levels.limits.light.lines: 100`)``. See [level limits](contract.md#level-limits).

A **level ceiling** keeps a path at most `light`, unless a gated signal fires. For example, this ceiling keeps a large
change to the marketing pages light:

```json
{
  "signals": {
    "levels": { "ceilings": [{ "paths": ["apps/marketing/**"], "level": "light" }] }
  }
}
```

- `level` is only `light`. The ceiling applies only when every changed path matches it.
- A trust root or another protected path never gets a ceiling. A gated signal, such as `sensitive-code` or an unclear
  request, turns it off.
- Only the ceilings of the run base apply. The level line names the rule, such as
  ``light (repo rule: `apps/marketing/**`)``. See [level ceilings](contract.md#level-ceilings).

An organisation can bound these rules for every repository with an **organisation cap** in its policy file. For
example, this cap lets no repository raise the `light` line limit above 80, and turns ceilings off:

```json
{
  "signals": {
    "levels": { "cap": { "light": { "lines": 80 }, "ceilings": false } }
  }
}
```

A repository limit above the cap counts as the cap. The cap never tightens a built-in limit. See
[organisation cap](contract.md#organisation-cap).

To choose a level rule, run `adlc-next stats`. It counts how often review raised a `light` run, and with 20 light runs
or more it proposes a tighter or a looser rule. `adlc-next stats --records` counts the same from the committed run
records, so it covers the runs of every clone. `adlc-next stats --records` also shows the share of runs at each
level, the most common cause of each raise, and the runs that missed `light` only by the line limit or only by the
module limit. See [review raises](contract.md#review-raises).

A change to CODEOWNERS files only raises `ownership-change`, not `trust-root-change`. A person approves the plan, and
the second opinion does not run. To keep the second opinion, add the CODEOWNERS path to `trust-root-change`. See
[ownership-only changes](contract.md#ownership-only-changes).

### Model families

Reviewers and `second-opinion` use a model from another **family** than the builder's. The family of a model is the
text before the first `/` of its id, so `acme/large` and `acme/small` are one family.

A gateway can serve aliases, such as `virt/frontier` and `virt/mid`, that point to models of different vendors. List
the alias prefix in `models.virtualFamilies`. Each alias under it is then its own family:

```json
{
  "models": {
    "strengths": { "mid": ["virt/mid"], "frontier": ["virt/frontier"] },
    "virtualFamilies": ["virt"]
  }
}
```

- `virt/mid` and `virt/frontier` are two families. The same alias is always one family.
- ADLC cannot see the vendor behind an alias. So the statement lists the independence as assumed, not proven.
- Point each alias of one prefix at a different vendor. Otherwise the family rule claims an independence that is not
  real.
- `adlc-next doctor` marks each role whose model is under a listed prefix. It also names a prefix that no model uses.

#### Choose the families of a repository

`models.families` lists the families that roles can resolve to. Choose families, not exact model ids. ADLC picks
the models, so the repository follows each new release of the built-in defaults.

```json
{ "models": { "families": ["anthropic", "openai"] } }
```

- Without `families`, every family is allowed.
- A role whose built-in model is outside `families` resolves from its strength (`cheap`, `mid` or `frontier`), limited
  to the allowed families. Each built-in strength lists a model for each supported family.
- A role that you pin outside `families` is an error. The error names the role. Add its family to `families` or pin a
  model of an allowed family.
- A section that sets only `families` keeps the built-in role choices.
- `virtualFamilies` does not count toward `families`.
- With two or more families, reviewers still use a family other than the builder's. With one family, reviewers stay in
  the builder's family and each review statement records `reviewer-other-family` as missing. The approver has no other
  family, so a person decides each approval. A family that `virtualFamilies` lists is not one family, so doctor and
  `init` print no such note for it.

`adlc-next init` writes no `models` section, so a new repository follows the built-in defaults. Without
`models.families`, `init` prints one `agent: models` line. The agent lists the models that it can reach and the
families that you want, writes them to a file as `{"available": [...], "families": [...]}`, and runs
`adlc-next init --agent-models <file>`. ADLC checks the answer and proposes `models.families`.
`adlc-next init --agent-models <file> --apply-proposals` writes it. ADLC accepts the families only when the first
model of each strength for them is in `available`, because roles resolve to that model.

`adlc-next doctor` prints the allowed families. It also notes a `models` section that equals an earlier copy of the
built-in defaults. Remove such a section, or replace it with `families`.

### Review caps and fallback reviewer

```json
{
  "review": {
    "maxReopens": 2,
    "timeoutSeconds": 600
  },
  "models": {
    "roles": {
      "reviewer.tests": {
        "model": "acme/tests",
        "fallback": "acme/reviewer-fallback"
      }
    }
  }
}
```

- `review.maxReopens` caps reopened review rounds and fix-review passes in one round. It is an integer from 0 to 20.
  The default is 2. After the cap, review and second opinion stop reopening each other, and the open findings of
  the final round become follow-ups marked as found in the final round. Each team sets its own value.
- `review.timeoutSeconds` is the time limit of a reviewer role of `review` or `second-opinion` that names an explicit
  fallback model. It is an
  integer from 1 to 86400. The default is 600. When the first reviewer does not answer in time, ADLC dispatches the
  fallback with the same packet. The fallback has no time limit. A role without a fallback model has no time limit.
  `review.reviewerTimeoutSeconds` is accepted as an alias.
- ADLC reads both review settings from the run base only.

### Other repository settings

| Key | What it does |
|---|---|
| `models` | The model for each strength (`cheap`, `mid`, `frontier`) and role, the allowed model families and the virtual family prefixes (see [model families](#model-families)). Without a section, the built-in defaults apply; `init` writes none. `adlc-next start --model <role>=<model>` sets the model of `planner`, `builder` or `fixer` for one run. See [models for one run](contract.md#models-for-one-run). |
| `testFirst.mode` | `on` or `off`: whether a builder writes a failing test before the code changes. With `off`, the builder writes the tests with the code at `build`. `build` and the gate then need a changed test for a change with `behavior-change`. The default is `off`. A repository `on` wins over a personal `off`, and a personal value wins over a repository `off`. The owner can change it for one run until the plan approval. ADLC reads it from the run base when the run starts. An organisation policy can keep it on with `{"lock":{"testFirst.mode":"on"}}`: the gate then gives a finding for a run with test-first off. The setting is experimental. See [test-first off](contract.md#test-first-off). |
| `mutation.mode` | `off` or `on`: whether the mutation step runs mutants. With `off`, the step writes a [preview](contract.md#mutation-preview) of what it would run, and the run goes on without a mutation pass. The default is `off`. A personal `off` or `on` wins over it, and the owner can turn it off for one run. ADLC reads it from the run base when the run starts. See [mutation off](contract.md#mutation-off). |
| `mutation.workers` | How many [workers](contract.md#mutation-parallel-workers) run mutants at the same time: from 1 to 8, or `auto` for half of the cores that the process may use. The default is 1, which turns workers off. Only packs that allow workers use them: the TypeScript pack in worker copies, and the Rust pack on its switched build. ADLC uses at most one worker per core. |
| `mutation.runawayMinutes` | The estimated time, in whole minutes from 0 to 1440, above which a mutation run [pauses for the owner](contract.md#mutation-runaway-pause) before its first mutant. The owner replies `retry` or `continue`; mutation never ends the run. After `retry`, a run that takes this long beyond its estimate pauses again. After `continue`, the run does not pause again. The default is two step budgets (normally 50 minutes). Set 0 to pause every fresh run with pending mutants, with no later pause. ADLC reads this setting from the run's [config commit](contract.md#the-runs-config). |
| `review.rounds` | Still valid, from 1 to 5, but it does not change a run. Review runs one round of reviewers and proves a fix by ADLC's checks. |
| `review.autofix` | The team default of the [`review.autofix`](#personal-settings) level: `high`, `medium` or `low`. A personal value wins over it. ADLC reads it from the run base. |
| `review.maxReopens` | The reopen cap for review rounds and fix-review passes, from 0 to 20. The default is 2. ADLC reads it from the run base. See [review caps and fallback reviewer](#review-caps-and-fallback-reviewer). |
| `review.timeoutSeconds` | The time limit of a reviewer role with an explicit fallback model, from 1 to 86400 seconds. The default is 600. ADLC reads it from the run base. See [review caps and fallback reviewer](#review-caps-and-fallback-reviewer). |
| `review.reviewers` | Extra paths for the `contract` and `accessibility` reviewers, and lower limits for `spec-diff`. |
| `pullRequest.skipTokens` | Extra CI-skip markers that a pull request title or description must not contain. |
| `pullRequest.feedbackRounds` | The most feedback rounds that one run may take, from 1 to 20. The default is 10. See [a feedback round](contract.md#pull-request-a-feedback-round). |
| `rounds.perCause` | The automatic agent rounds after planning for one cause, from 1 to 50. The default is 2. Each round gives the agent new tries in place of an owner question. ADLC reads it from the run base. See [the automatic retry](contract.md#rules-for-done-the-automatic-retry). |
| `rounds.perRun` | The automatic agent rounds in one run, from 1 to 50. The default is 8. At the limit, the run ends with a report and no question. ADLC reads it from the run base. |
| `rounds.maxCostUsd` | The run's cost in US dollars at which ADLC gives no more automatic rounds, a number above 0. There is no default. ADLC checks it only when the harness reports the whole cost; otherwise the end report says that the cost was not known. ADLC reads it from the run base. |
| `setup.command` | A setup command of one line, such as a dependency install. ADLC reads it from the run base and runs it once for each checkout, before the first step that runs the project's commands. A failure refuses as a setup problem. See [the setup command](contract.md#repository-setupcommand). |
| `pullRequest.titlePattern` | A regular expression of at most 200 characters that each pull request title must match. ADLC reads it from the run base. See [the title and commit subjects](contract.md#pull-request-the-title-and-commit-subjects). |
| `pullRequest.titleRule` | A team rule for pull request titles, one line of at most 200 characters, for example "Name the area in the scope". It wins over a personal title rule. ADLC reads it from the run base. See [the title and commit subjects](contract.md#pull-request-the-title-and-commit-subjects). |
| `commit.subjectPattern` | A regular expression of at most 200 characters that the subject of each commit of a run must match. `done` refuses a commit that breaks it before the commit leaves the machine. Merge commits are exempt. ADLC reads it from the run base. See [the title and commit subjects](contract.md#pull-request-the-title-and-commit-subjects). |
| `pullRequest.earlyDraft` | `false` stops the run from opening a draft pull request before review. The `pull-request` step then opens the pull request ready, unless personal `pullRequest.draft` is `true`. The default is `true`. ADLC reads it from the run base. See [the early draft](contract.md#pull-request-the-early-draft). |
| `premortem.specExamples` | `"shadow"` asks the premortem for up to 5 spec examples and counts the undecided ones in `adlc-next stats`. The run does not use them: no question, no refusal, nothing for the builder. The default is `"off"`. ADLC reads it from the run base. See [the premortem](contract.md#premortem). |
| `pullRequest.artifacts` | The team's artifacts level: `off`, `complex`, `most` or `every`. It says how often a run publishes the run report and the architecture tour on the pull request's Artifacts tab. The default is `complex` with a GitHub origin and `off` without one. A personal value wins over it. ADLC reads it from the run base. Eval runs always use `off`. See [artifacts](contract.md#pull-request-artifacts). |
| `screenshots.comment` | The pull request comment that starts the repository's own screenshot tool, such as `"[agent screenshots]"`. When the request or the spec asks for a screenshot, ADLC posts it once after the `pull-request` check passes. ADLC reads it from the run base. See [screenshots](contract.md#pull-request-screenshots). |
| `publication.branchMirror` | `false` stops a run from publishing to the [branch mirror](contract.md#the-branch-mirror) when origin refuses `refs/adlc/*`. Then such a remote refuses `start`. The default allows the mirror. It steers only ADLC; the gate accepts either name. |
| `publication.pushRunBranch` | When ADLC pushes the run branch after a `done`, so commits survive a lost container. A `done` that adds only run data pushes nothing: `"cloud"` (the default) only in a Claude Code cloud session, `true` always, `false` never. The push is fast-forward only and never forced. See [the run branch at done](contract.md#the-run-branch-at-done). |
| `planReview.team` | `true` opens each plan for team review before approval. |
| `planReview.diagram` | The team's plan diagram level: `off`, `complex`, `most` or `every`. It says how often the planner lists the parts of the planned change for an architecture diagram, which the agent draws and shows in the chat before plan approval. The default is `complex`. A personal value wins over it. ADLC reads it from the run base. See [the plan diagram](contract.md#packet-field-plandiagram). |
| `gate.mode` | `off`, `warn` or `enforce` for the pull request gate. It takes precedence over the `--mode` flag. |
| `gate.allowExpress` | `true` lets the gate accept a plan that the express lane approved (`approval.express`), as an owner approval. The default is `false`. The gate reads it only from the run base or the organisation policy, so a pull request cannot turn it on. See [express approvals](contract.md#express-approvals). |
| `gate.botAccounts` | Host logins, such as `dependabot[bot]`. The gate passes their dependency-only pull requests without a run. See [contract §10](contract.md#10-the-pull-request-gate). |
| `gate.exemptPaths` | Relative path globs, such as `docs/**`. The gate passes a pull request without a run when every changed path matches. A path under `.adlc/`, a trust root and the signals of [exempt paths](contract.md#exempt-paths) keep the normal rules. The gate reads it only from the run base or the organisation policy. |
| `gate.requireOfficialBuild` | `true` makes the gate fail a statement whose tool build is absent or not an official adlc-next release. `false`, the default, warns. The gate reads it only from the trusted base or the organisation policy. The policy can lock it with `lock["gate.requireOfficialBuild"]`. See [producer disclosure](contract.md#producer-disclosure-and-tool-versions). |
| `gate.minToolVersion` | A version, such as `0.2.0`. The gate warns on a statement from an older adlc-next build, or fails when `gate.requireOfficialBuild` is `true`. The default is none. The gate reads it only from the trusted base or the organisation policy. The policy can lock it with `lock["gate.minToolVersion"]`. See [producer disclosure](contract.md#producer-disclosure-and-tool-versions). |
| `gate.newerWriter` | `warn` or `fail`. `warn`, the default, warns on a statement from a newer adlc-next with data the gate does not know; `fail` fails. The step reads "Not checked" in either case. The gate reads it only from the trusted base or the organisation policy. The policy can lock it with `lock["gate.newerWriter"]`. See [producer disclosure](contract.md#producer-disclosure-and-tool-versions). |
| `ADLC_BUILDERS` | A GitHub variable that lists the allowed local builders, as a JSON array with single or double quotes or a comma list of GitHub logins, such as `['builder-login']`. A local build whose statements a listed login signed appears only in the folded disclosures, also under `gate.requireOfficialBuild`. Logins compare case-insensitively. A value that does not parse lists no builder and gives one visible warning. Without the variable, every local build stays a visible warning. The gate reads it from the job environment, not from the repository. See [producer disclosure](contract.md#producer-disclosure-and-tool-versions). |
| `policy` | The path of the organisation policy file, in this repository. |
| `links.allowedHosts` | Hosts, such as `"docs.example.com"`, whose links in an outside issue body the planner reads without an owner question. At most 50 distinct host names, without a scheme, a port or a path. Each matches only that exact host. ADLC reads it from the run base, so a branch cannot add a host. See [links in outside text](contract.md#links-in-outside-text). |
| `links.publicHosts` | Hosts, such as `"github.com"`, whose links the run record may hold. Each other link in the record becomes `[private link]`, so a link to a private host does not reach a public branch. At most 50 distinct host names; each matches only that exact host. Without the key, the record keeps every link. ADLC reads it from the run base. See [links that may not be committed](contract.md#links-that-may-not-be-committed). |
| `harnessOwned` | Path patterns that every step may write, such as `[".harness/notes/**"]`. Use it for a harness's own files and for agent notes. Add the folders to `.gitignore` too. See [agent notes](contract.md#agent-notes). |

### Update settings

`.adlc/updates.json` holds the repository's settings for ADLC updates. It is a separate file from `.adlc/config.json`
on purpose: older cores never read it, so you can add it before every person has a core that knows it. Do not put
these keys into `.adlc/config.json` or the organisation policy file, because older cores refuse unknown keys there.

```json
{
  "schema": "adlc.updates/1",
  "auto": "on",
  "lock": true,
  "waitHours": 2,
  "advisories": { "repository": "example-org/example-private", "path": "advisories/advisories.json" }
}
```

| Key | What it does |
|---|---|
| `schema` | Optional. `adlc.updates/1`. A file with another schema sets nothing. |
| `auto` | `on` lets ADLC install a newer release by itself after a `start`, between runs. `off`, the default, only tells each person at `start` that a newer release exists. A person's [`update.auto`](#personal-settings) wins over it, unless `lock` is `true`. See [automatic updates](contract.md#automatic-updates). |
| `lock` | `true` makes `auto` win over each person's `update.auto`. The default is `false`. |
| `waitHours` | How long a new release waits after its publish time before it installs, from 0 to 72. The default is 2. A release that fixes a known problem of the installed core, or a core below the minimum version, does not wait. |
| `advisories` | One extra [advisories](glossary.md) file to read besides the public one: a repository `owner/name` and a path in it. Each person reads it with their own `gh`. A file that a person cannot read gives one doctor line and nothing at `start`. |

Every key is optional. ADLC ignores unknown keys and each value that it cannot read. `start` reads the file at the run
base. Doctor reads it at the default branch, or at `HEAD` when there is no default branch. See
[advisories](contract.md#advisories) and [update settings](contract.md#update-settings).

## Personal settings

View your settings:

```sh
adlc-next settings
```

Change one:

```sh
adlc-next settings set owner.away 10m
```

Return one to its default:

```sh
adlc-next settings unset owner.away
```

The web dashboard also has a settings page, at `/settings/you`. It shows each setting with its value and its default,
and you can change or reset it there.

Its Repository tab shows the settings of each repository, grouped by phase, with a form for each one. A change there
does not write the file. **Review and request** shows your changes, the line diff of `.adlc/config.json` and any
problem. It then starts an `/adlc-next` request that applies them as a JSON merge patch, so the change goes through a
run and a pull request. See [repository changes from the dashboard](contract.md#repository-changes-from-the-dashboard).

`adlc-next settings` lists every key. The table below shows the common ones.

To change a setting for one run only, say so when you start the run, for example "grill me" or "hold the pull
request". The agent passes your words, and the run posts one line for each setting that changed. Your settings file
does not change. On the command line, use `adlc-next start --set <key>=<value>`. See
[settings for one run](contract.md#settings-for-one-run) for the keys.

| Key | Values | Default | What it does |
|---|---|---|---|
| `worktree.mode` | `reuse`, `new`, `ask`, `off` | `reuse` | Where new work runs. `reuse` takes an idle worktree that `adlc-next` made, or makes one. `new` makes a new worktree for each run. `ask` asks each time. `off` works in the current folder. See [new work in a worktree](contract.md#new-work-in-a-worktree). |
| `owner.away` | `off`, `5m`, `10m`, `30m`, `1h` | `off` | Takes an eligible planning question's recommended answer after this wait. It never answers a [marked agent-asked question](contract.md#questions-the-agent-asked) or approves a plan. |
| `pullRequest.hold` | `true`, `false` | `false` | With `false`, the run opens a draft pull request before review and finishes it after the certificate. With `true`, it opens no pull request, not even the draft, and stops after the certificate until you say "open the pull request". |
| `pullRequest.draft` | `true`, `false` | `false` | Keeps the pull request a draft when the run ends. The run opens it as a draft before review; with `false`, it marks it ready at the end. See [the early draft](contract.md#pull-request-the-early-draft). |
| `pullRequest.issueComment` | `true`, `false` | `false` | After the pull request opens, comments on the named GitHub or Linear issue where the build differs from what the issue states. See [the issue comment](contract.md#pull-request-the-issue-comment). |
| `pullRequest.artifacts` | `off`, `complex`, `most`, `every` | unset | How often a run publishes artifacts on the pull request's Artifacts tab, a GitHub preview that each reader turns on. ○○○ `off` publishes none. ●○○ `complex` and ●●○ `most` publish the run report only when something is unusual, and the tour only when the judge rates the change complex, or medium or more. ●●● `every` publishes the report on every run and the tour on every code change. Unset, the repository's value applies, then `complex` with a GitHub origin or `off` without one. `adlc-next start --artifacts <level>` sets it for one run. Eval runs always use `off`. See [artifacts](contract.md#pull-request-artifacts). |
| `pullRequest.description` | `update`, `keep` | `keep` | What a run does with the description of a pull request that the branch already had. The run never asks. `update` lets the run rewrite it. `keep` keeps the authors' text. The run always adds its footer block with the findings. See [an earlier description](contract.md#pull-request-an-earlier-description). |
| `pullRequest.titleRule` | text with `{type}`, `{scope}`, `{emoji}`, `{title-N}`, `{ticket-id}` | `{type}({scope}): {title-50}` | A template for pull request titles, filled best effort by the agent, for example `{type}({scope}): {title-50} {emoji}`. The repository's title rule wins over it. The planning agent receives it, so the draft pull request title follows it. Commit subjects keep the form `type(scope): summary`. |
| `pullRequest.descriptionRule` | text | empty | A rule for pull request descriptions, for example "Lead with the user". It never removes a heading of the repository's template. |
| `commit.subjectRule` | text with `{type}`, `{scope}`, `{emoji}`, `{title-N}`, `{ticket-id}` | `{type}({scope}): {title-50}` | A template for commit subjects, filled best effort by the agent, for example `{type}({scope}): {title-50} {emoji}`. The repository's `commit.subjectPattern` wins over it. |
| `branch.nameRule` | text with `{git-username}`, `{whoami}`, `{type}`, `{ticket-id}`, `{title-N}` | `{git-username}/{ticket-id}` | A template for new branch names, filled best effort by the agent, for example `{type}/{ticket-id}-{title-30}`. `{type}` is the commit type, `{title-N}` is a kebab-case title, and the rule's other text stays as it is. |
| `session.titleRule` | text with `{flag}`, `{ticket-id}`, `{phase-key}`, `{phase-value}`, `{status}`, `{title}`, `{pr}`, `{repo}`, `{id}` | `{flag}{ticket-id} · {phase-key} · {title}` | The session title template, such as `⏳ #242 · P3 · Export rows`. Empty parts drop their separators. Plain text, without any part, names the session exactly as written. An empty value turns title updates off. See [session titles](contract.md#session-titles-1). |
| `task.nameRule` | text with `{flag}`, `{ticket-id}`, `{phase-key}`, `{phase-value}`, `{status}`, `{title}`, `{pr}`, `{repo}`, `{id}` | `{flag}{ticket-id} · {title}` | The OpenChamber worktree task name template, such as `⏳ #242 · Export rows`. It takes the parts of the session title. An empty value turns task names off. See [task names](contract.md#task-names). |
| `questions.level` | `default`, `close-calls`, `every-choice` | `default` | How many choices the planner asks you about. |
| `questions.agentAnswers` | `true`, `false` | `true` | Counts an answer that your agent reports you gave earlier, without asking you again. This includes the decisions that the agent lists in the start context. The plan approval lists them. |
| `notify.waiting` | `true`, `false` | `true` | Lets adlc-next send its own notification when a run finishes, and when it stops abruptly. Your harness may still notify you, whatever this setting is. |
| `update.auto` | `on`, `off` | unset | Whether ADLC installs a newer release by itself after a `start`, between runs. Unset, the repository's `auto` in [`.adlc/updates.json`](#update-settings) applies, then `off`. A repository that sets `lock` wins over it. Only an official release build updates itself, and it never installs while an open run would go back a step. The next `start` says `Updated to v<x>.` See [automatic updates](contract.md#automatic-updates). |
| `planReview.team` | `true`, `false` | `false` | Opens the plan for team review before approval. |
| `planReview.diagram` | `off`, `complex`, `most`, `every` | `complex` | How often the planner lists the parts, flows and changes of the planned change for an architecture diagram. The agent draws the diagram from the list and shows it in the chat after the approval request and before the approval prompt. ○○○ `off` draws none. ●○○ `complex` and ●●○ `most` draw it only when the planner rates the change complex, or medium or more. ●●● `every` draws it for every plan. At a later approval request of the same run, the agent first asks whether to redraw it. Unset, the repository's value applies, and then `complex`. `adlc-next start --diagram <level>` sets it for one run. See [the plan diagram](contract.md#packet-field-plandiagram). |
| `planReview.showSpec` | `off`, `chat`, `file`, `both` | `off` | Where the spec shows during plan approval, beside the approval prompt. `off` (Prompt only) shows only the prompt, `chat` (Chat) also shows the plan text in the chat, `file` (Open file) also opens the spec file, and `both` (Chat and file) shows the chat text and opens the file. For `off` and `file`, the chat shows only the notices, if any. Without an approval prompt, the plan text still shows in the chat. The approval prompt always holds a summary and a link to the full spec. See [plan approval in the chat](contract.md#plan-approval-in-the-chat). |
| `approval.express` | `true`, `false` | `false` | Lets ADLC approve eligible plans without a person. The gate accepts this only if the repository sets `gate.allowExpress`. |
| `review.autofix` | `high`, `medium`, `low` | `medium` | Which confirmed review findings the fixer fixes. `high` fixes high and critical findings, `medium` also medium findings, and `low` every finding. Findings below the level become follow-ups. It wins over the repository's `review.autofix`. A run keeps the level it started with. See [review rounds](contract.md#review-rounds). |
| `testFirst.mode` | `on`, `off` | `off` | Whether a builder writes a failing test before the code changes. Unset, the repository's `testFirst.mode` applies, then `off`. With `off`, the builder writes the tests with the code at `build`, and `build` refuses a change with `behavior-change` that changes no test. A repository `on` wins over a personal `off`. To turn it on, use `adlc-next settings set testFirst.mode on`, or add `{"testFirst":{"mode":"on"}}` to `.adlc/config.json`. For one run, say "with test-first" or use `--set testFirst.mode=on`, or `off` to turn it off. Use `normal` to remove that run override. A run keeps the mode it has at plan approval. The setting is experimental. See [test-first off](contract.md#test-first-off). |
| `mutation.mode` | `off`, `on` | `off` | Whether the mutation step runs mutants. Unset, the repository's `mutation.mode` applies, then `off`. With `off`, the step writes a preview of what it would run. The pull request says nothing about mutation. To turn mutation on, use `adlc-next settings set mutation.mode on`, or add `{"mutation":{"mode":"on"}}` to `.adlc/config.json`. To turn it off for one run, say "without mutation" or use `--set mutation.mode=off`. Use `normal` to remove that run override and return to the personal or repository value. A run keeps the mode it has at plan approval. See [mutation off](contract.md#mutation-off). |
| `humanGates.level` | `strict`, `standard`, `autonomous` | `standard` | The level that your standing grant carries (`adlc-next grant --standing`). Without a standing grant, it loosens no gate. See [run grants](contract.md#run-grants). |

Only you can turn on `owner.away`, in a terminal or through an exact confirmation prompt. An agent can only turn it
off.

The same file also holds `harnesses`: the harnesses that `adlc-next setup` connected, each `on` or `off`. It is a
record, not a setting, so `adlc-next settings` does not list it. Change it with `adlc-next setup` and
`adlc-next disable`. See [setup, disable or uninstall](contract.md#setup-disable-or-uninstall).

The file can also hold `links.allowedHosts`: the link hosts that you chose to always allow, for example
`{"links": {"allowedHosts": ["docs.example.com"]}}`. It is a record, not a setting, so `adlc-next settings` does not
list it.

ADLC adds a host when you reply `always allow <host>` to a link host question. Remove a host by hand. See
[links in outside text](contract.md#links-in-outside-text).

## Environment variables

Set secrets in a safe way, for example from a password manager. Never commit them.
This table lists the common variables.

| Variable | What it does |
|---|---|
| `ADLC_CURL` | The absolute path of curl, when the one on `PATH` is too old. ADLC runs this program for the advisory check. |
| `ADLC_NEXT_BIN` | The absolute path of the binary, when OpenCode cannot find it on `PATH`. |
| `ADLC_NEXT_HEAVY_SLOTS` | Optional. How many heavy check commands, such as tests, mutants and static checks, the runs of one repository run at the same time: a whole number from 1 to 256, or `off`. Unset or `auto` means half of the cores that the process may use, at least 1. The limit is always off in eval mode and in CI. See [heavy checks: slots](contract.md#heavy-checks-slots). |
| `ADLC_NEXT_CARGO_TEST_WRAPPER` | Optional absolute path of an executable that runs configured Cargo test commands. ADLC passes the resolved Cargo path and its arguments to the wrapper without a shell. Set it before OpenCode starts. `adlc-next doctor` checks the value. |
| `ADLC_NEXT_GH` | The absolute path of `gh`, when OpenCode cannot find it on `PATH` or ADLC does not trust its folder. ADLC uses it to read named issues and your `gh` login. |
| `GH_TOKEN`, `GITHUB_TOKEN` | A GitHub token for ADLC. `GH_TOKEN` wins. Without either, ADLC uses your `gh` login. |
| `GITHUB_API_URL` | The API URL for GitHub Enterprise. |
| `GH_CONFIG_DIR` | The folder of your `gh` login, when a custom `XDG_CONFIG_HOME` hides it. |
| `ADLC_NEXT_SETTINGS` | Another path for the personal settings file. |
| `ADLC_NEXT_REPOS` | Another path for the repository list of the dashboard. An empty value turns the list off. The default is `$XDG_STATE_HOME/adlc/repos.json`, else `~/.local/state/adlc/repos.json`, and `%LOCALAPPDATA%\adlc\repos.json` on Windows. See [the dashboard repository list](contract.md#dashboard-repository-list). |
| `ADLC_NEXT_NOTIFIER` | Optional. A program that shows your notifications, such as those of `notify.waiting`. ADLC runs it with the title and the text as two arguments, without a shell, and gives it five seconds. When the harness shows notifications itself, ADLC does not run it. The default is `osascript` on macOS, and no notification elsewhere. See [notifications](contract.md#notifications). |
| `ADLC_NEXT_GRANT` | Optional. The absolute path of a signed [run grant](glossary.md) file, with its signature beside it as `<file>.sig`. `start` binds a valid grant to the new run. The default is no grant. See [run grants](contract.md#run-grants). |
| `ADLC_NEXT_EVAL` | Optional. The absolute path of an eval config. It turns on eval mode: an unattended test run, in which the config answers the questions, the plan approval and the handovers. Unset or empty means off, the default. Only the process that starts ADLC can set it. See [eval mode](contract.md#turning-eval-mode-on). |
| `ADLC_NEXT_HOOK_TIMEOUT_MS` | Optional. A shorter deadline, in milliseconds, for ADLC to answer a Claude Code hook. The default and the maximum is 45000. A larger value has no effect. See [hook.mjs](../adapters/claude-code/hook.mjs). |

The pull request gate reads only `GITHUB_TOKEN`, not `GH_TOKEN`.

Most of these variables are [route variables](contract.md#route-variables). Set them before you start the harness and
keep them for the whole run. A run refuses `next`, `done`, `answer` and `approve` when one of them changed after
`start`. Under Claude Code, ADLC also refuses a value that Claude Code did not start with.

Review and second-opinion always run as harness subagents. Their statements name the harness.

The triage subagent decides signals that rules cannot decide. It runs only as a harness subagent, when the adapter
can [run a triage subagent](contract.md#the-judge-through-the-harness). ADLC also reads the old role name
`judge`, the old capability `judgeDispatch`, the old field `judgeReplies` and the old flag `--judge-reply`. When no
triage subagent can answer, ADLC adds the unclear signals. Then more runs ask questions and need plan approval.
