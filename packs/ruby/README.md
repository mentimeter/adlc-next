# Ruby pack

The Ruby pack lets the core check, lint and mutate Ruby code. It owns `.rb` files. [`pack.json`](pack.json) lists its
commands and file globs. The contract rules for every pack are in
[contract 11.1](../../docs/contract.md#111-language-pack).

The pack is a first version. [What the pack does not do yet](#what-the-pack-does-not-do-yet) lists its limits. Read
them before you rely on a Ruby run.

## Install the tools

The pack runs Ruby and Bundler from your `PATH`. It runs no format check and no linter check. If your repository uses
RuboCop, install it in your bundle:

```sh
bundle install
bundle exec rubocop --version
```

- If `adlc-next doctor` reports `pack-tools ruby: missing`, install the program it names.
- `adlc-next init` and `adlc-next doctor` detect the pack from a `Gemfile` at the top of the repository.
- A missing `bundle` at `static-checks` refuses with `setup` when a repository check runs it. A `setup` refusal does
  not spend a try.
- If you cannot install the tools, tell the owner. After a handover, the owner can fix the setup and reply `retry`.

## What the pack checks

| Step | Checks |
|---|---|
| `test-first` | No pack checks. Repository format and lint checks run on changed tests. |
| `static-checks` | No pack checks. Repository checks run on the changed files. |
| `mutation` | The syntax check on the unmutated code, and on each mutant that fails the tests |

- The syntax check parses each file with the Ruby interpreter (CRuby). A mutant that does not parse counts as unviable,
  not as killed.
- The core starts commands without a shell.

The pack has no format check and no linter check. Add your formatter and linter, such as RuboCop, as repository checks
with `"kind": "format"` and `"kind": "lint"`. Both also run at `test-first`. See
[repository checks](../../docs/configuration.md#repository-checks). For example:

```json
{
  "repositoryChecks": [
    { "name": "lint", "kind": "lint", "command": "bundle exec rubocop --force-exclusion {files}", "paths": ["**/*.rb"] }
  ]
}
```

- `{files}` expands to one argument per matching changed Ruby file. [Contract 11.1](../../docs/contract.md#static-checks)
  gives the rules.
- `--force-exclusion` keeps the `Exclude` lists of your `.rubocop.yml` in force for files that the command names.
- RuboCop checks each changed file as a whole, not only its changed lines.

## What the pack does not do yet

- **No type check.** The pack runs no type checker, such as Sorbet or Steep.
- **No formatter or linter.** The pack names no format or lint check. Add RuboCop or another tool in
  `repositoryChecks`.
- **No Ruby security lint.** The pack has no `lint.json`. The shared text rules still check every changed file.
  See the [lint guide](../../crates/adlc-lint/README.md).
- **No per-test results by default.** `build` proves the tests of `test-first` from the exit code of your test command.
  A filter or a skip in the command can leave a test out. The run then records the tests that it did not prove. See
  [per-test results](#per-test-results).
- **No faster mutation.** The pack has no switched build and no related-test form. Each mutant writes into your source,
  runs your whole test command and restores the source. On a large repository, set a test command that runs only the
  tests of the change. See the [contract](../../docs/contract.md#scoped-test-commands).
- **No mutant selection.** `rules.json` has no `select`, so every generated mutant runs.
- **Only `.rb` files.** The pack does not own `.rake` files, `Rakefile`, `Gemfile`, `*.gemspec` or `config.ru`.
- **No workers.** Mutants run one at a time.
- **Tested on Linux.** CI runs the Ruby tests on Linux. The macOS and Windows suites run only on request.

## Repository settings

### Repository settings in `.adlc/config.json`

Set your test command and, if needed, add your formatter and linter:

```json
{
  "test": { "command": "bundle exec rspec" },
  "repositoryChecks": [
    { "name": "lint", "kind": "lint", "command": "bundle exec rubocop --force-exclusion {files}", "paths": ["**/*.rb"] }
  ]
}
```

- The pack has no static check to replace. A `staticChecks` entry for the removed `ruby/rubocop` check is refused; use
  `repositoryChecks` instead.
- The run reads these settings from `.adlc/config.json` at the run base, or at `HEAD` when the base has no test
  command. Choose the commands before the run starts.
- `adlc-next init` proposes `bundle exec rspec` only when it finds an `.rspec` file or an `rspec` gem in the `Gemfile`.
  For another test runner, set the command yourself.

### Per-test results

A repository can opt in to per-test results with `"test": { "results": { "ruby": "junit" } }` in `.adlc/config.json`.
Then `build` refuses when a test of `test-first` did not run, or was skipped or filtered out.

The core runs `test.command` without a shell, so write the reporter setting in a script. The core sets
`ADLC_NEXT_TEST_RESULTS` to the file that the script must write. With the
[rspec_junit_formatter](https://github.com/sj26/rspec_junit_formatter) gem, a script such as `bin/ci-test` can run:

```sh
bundle exec rspec --format RspecJunitFormatter --out "$ADLC_NEXT_TEST_RESULTS"
```

The formatter names the spec file in the `file` attribute of each `testcase`. The core reads that attribute.
[The contract](../../docs/contract.md#per-test-results-at-build) has the exact rule.

## Test files

Test files match `testFiles` in [`pack.json`](pack.json):

- files under a `spec/` or `test/` folder, at any depth, such as `spec/spec_helper.rb` and
  `components/billing/spec/invoice_spec.rb`;
- files named `*_spec.rb` or `*_test.rb`.

So `test-first` can write specs and the helpers next to them. The core does not mutate these files.

These spellings count as a focus or a skip when a change adds them to an existing test file: `focus`, `fit`,
`fdescribe`, `fcontext`, `xit`, `xdescribe`, `xcontext`, `skip`, and `pending` with an argument. The full list is
`testFocusSkipMarkers` in [`pack.json`](pack.json).

## Write tests during mutation

- Add or change tests in a test file that this run created at `test-first`, or in **new test files** whose names end in
  `_spec.rb` or `_test.rb`. See [contract 6](../../docs/contract.md#mutation-tests-in-run-owned-files).
- A new file under `support`, `factories`, `fixtures` or `helpers` is not a new test. Specs often load those folders for
  every test.
- Test files that were on the base stay unchanged.
- Or explain intentional survivors in `.adlc/changes/{folder}/mutation.json`.

## Mutation data

### The rules

[`rules.json`](rules.json) is data only. It holds these mutations:

- comparison and equality swaps, `&&` and `||` swaps, and `and` and `or` swaps
- arithmetic, compound assignment, and decimal integer ±1
- booleans, `return` values and early returns
- removed `!`, and the negation of every `if`, `unless`, `while`, `until` and `?:` condition

Rule facts that the data cannot show:

- Only statements inside method bodies and blocks count as code. A changed `require`, class header, `attr_reader`,
  `def` signature or `end` alone gives no "changed code without mutants" report.
- The integer rules skip floats and integers that use `_`, `0x`, `0b` or `0o`.
- The `!` rule skips `not`. A class header, such as `class A < B`, is not a comparison.
- `+`, `-` and `*` also work on strings and arrays. A mutant of them can raise an error in a test, not change a result.

### The grammar

`ruby.wasm` is the unchanged `tree-sitter-ruby.wasm` asset from
[tree-sitter-ruby v0.23.1](https://github.com/tree-sitter/tree-sitter-ruby/releases/tag/v0.23.1).
Its MIT licence is in [LICENSE](LICENSE). Its SHA-256 is
`09a96427d7c72f0613ed470cd9812223fc4a91d6a9c025c0235cc6bd59ff96f4`. Verify it from this folder:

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

The synthetic [test repository](../../conformance/packs/ruby/test-repo) has a failing, a passing, a hollow and a strong
test. The hollow test leaves survivors. The strong test must kill every mutant.

- Ruby runs the tests with Minitest, which ships with Ruby. No gem is needed.
- So the fixture tests the pack's mutation and syntax check. It does not run RuboCop or RSpec.

In the test repository, run:

```sh
ruby -Ilib test/strong_test.rb
```

Then run the pack scenarios from the repository root:

```sh
cargo test -p adlc-packs --test it ruby_pack
```
