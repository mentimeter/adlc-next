# Python pack

The Python pack lets the core find, run and prove Python tests. It owns `.py` files. [`pack.json`](pack.json) lists
its file globs and its pytest form. The contract rules for every pack are in
[contract 11.1](../../docs/contract.md#111-language-pack).

[What the pack does not do yet](#what-the-pack-does-not-do-yet) lists its limits. Read them before you rely on a
Python run.

## Supported setups

| Part | Supported |
| --- | --- |
| Python | Python 3. CI tests with the Python 3 of the Linux and macOS runners. |
| Test runner | pytest. A unittest suite runs through pytest. |
| Environment | The project's own environment: `uv`, Poetry, PDM or an activated virtual environment. |
| Layouts | One project, a `src/` layout, nested packages and a `uv` workspace with several members. |
| Platforms | Linux and macOS. CI runs the Python tests on macOS when a run tests `adlc-packs` or the whole workspace. Windows is not supported. See [test it](#test-it). |

## Set up a repository

`adlc-next init` and `adlc-next doctor` detect the pack from a `pyproject.toml` or `setup.py` at the top of the
repository. Neither file names a test runner, so `init` proposes a pytest command only when the repository shows
pytest:

- a `pytest.ini`, `.pytest.ini` or root `conftest.py` file;
- a `[tool.pytest.ini_options]` or `[tool.pytest]` table, or a quoted `pytest` requirement, in `pyproject.toml`;
- a `[tool:pytest]` section in `setup.cfg`, or a `[pytest]` section in `tox.ini`.

The root lock file picks the command:

| Root lock file | Command | Beside the tests |
| --- | --- | --- |
| `uv.lock` | `uv run --locked pytest` | `uv run` syncs the environment first, so it can download and install packages. |
| `poetry.lock` | `poetry run pytest` | Installs nothing. |
| `pdm.lock` | `pdm run pytest` | Uses the project's environment. |
| None | `python3 -m pytest` | Runs the `python3` that is first on `PATH`. Activate the project's environment first. |

- `init` prints a `test: note:` line that says what the command does beside the tests.
- `init` and `doctor` install nothing and start nothing.
- `init` also sets up the static checks. See [static checks](#static-checks).
- The tests and every `conftest.py` run as they are. The core does not start or stop services, databases or containers
  for them, and it does not assume that the tests work offline.
- `adlc-next doctor` reports `pack-tools python: missing` when `python3` is not on `PATH`.

## Tests

| Class | Files | What it means |
| --- | --- | --- |
| Test | `test_*.py` and `*_test.py`, at any depth | `test-first` may write it. Mutation does not mutate it. |
| Test support | `conftest.py`, at any depth | Code that only tests run. `test-first` may not write it. Mutation does not mutate it. |
| Code | Every other `.py` file | A helper under a `tests/` folder, such as `tests/helpers.py`, is code. |

- `test-first` cannot write a new `conftest.py` fixture or a helper. A test of the run uses the fixtures that exist, or
  sets up its data in its own body.
- These spellings count as a focus or a skip when a change adds them to an existing test file: `mark.skip`,
  `mark.skipif`, `mark.xfail`, `mark.only`, `mark.focus`, `pytest.skip`, `pytest.xfail`, `pytest.importorskip`,
  `unittest.skip`, `unittest.skipIf`, `unittest.skipUnless`, `unittest.expectedFailure` and `skipTest(`. The full list
  is `testFocusSkipMarkers` in [`pack.json`](pack.json).

### What `test-first` takes as proof

At `test-first`, the core reads the summary of a failed pytest run ([contract
6](../../docs/contract.md#test-first-pytest-outcomes)).

| pytest outcome | Result |
| --- | --- |
| A test of the run fails, also a parametrized case | Proof |
| A collection, import or setup error, such as a missing fixture | Refused: the test did not run |
| No test collected or selected (exit code 5) | Refused |
| Only tests outside the run fail | Refused |
| A test of the run fails at the pytest-timeout limit | Refused |
| A skipped test or an expected failure | The command passes, so `test-first` refuses |

Import code that does not exist yet inside the test function, not at the top of the file:

```python
def test_refund_returns_the_amount() -> None:
    from billing.refund import refund

    assert refund(100) == 100
```

An import at the top of the file stops the collection, and the core refuses it.

### What `build` takes as proof

The core asks pytest for JUnit results itself. It appends `--junitxml=<file> --override-ini=junit_family=xunit1` to a
known pytest command, and reads the file ([contract 11.1](../../docs/contract.md#runner-results-at-build)).

- A known command is `pytest`, after nothing or one of these prefixes: `python -m`, `python3 -m`, `uv run`,
  `uv run --locked`, `uv run --frozen`, each `uv run` prefix with `--all-packages`, `poetry run` and `pdm run`. A
  folder before `pytest`, such as `.venv/bin/pytest`, counts.
- Each test of test-first needs a case in the results, and each of its cases must pass. A skipped case, an expected
  failure, a failed case and a collection error refuse. A results file that is missing, older than the command or not
  JUnit XML refuses.
- A command that sets `--junitxml`, `--junit-xml`, `--rootdir`, `-c` or `--config-file`, a wrapper script and any
  other form keep the exit code. The run then records the tests of test-first as not proven
  ([contract 11.1](../../docs/contract.md#tests-of-test-first-that-the-core-did-not-prove)).
- pytest names each file from its root folder. Keep the pytest config at the top of the repository. When a member folder
  holds its own `pytest.ini` and the command names that folder, the paths do not match, and `build` refuses.

## Static checks

The pack has one static check. It runs only when the repository configures mypy at the run base
([contract 11.1](../../docs/contract.md#checks-that-the-repository-configures)). Not every Python project uses mypy, so
the pack never assumes it.

| Check | Command | Runs when the root holds | Runs at `test-first` |
| --- | --- | --- | --- |
| `python/mypy` | `mypy` | `files` in the `[mypy]` section of `mypy.ini`, `.mypy.ini` or `setup.cfg`, or in the `[tool.mypy]` table of `pyproject.toml` | Yes, on its configured scope. |

- mypy writes no source file. It keeps its cache in `.mypy_cache`, which holds its own `.gitignore`. The core refuses
  a check that changes the tree.
- mypy checks the whole scope that its `files` setting names, not only the changed files.
- A check without its marker does not run. The `static-checks` instruction names it, and so do `doctor` and `init`.
  A change that adds the configuration turns the check on from the next run, because the core reads the run base. A
  change that adds a marker does not turn the check on for its own run, at `test-first` or at `static-checks`.
- At `test-first`, mypy checks the new test files that its `files` scope or its override holds. It gets no file
  arguments, so a new test outside that scope gets no mypy check. mypy allows these errors on new test files, for code
  that does not exist yet: a missing module, a missing module attribute, a missing attribute on a type (other
  diagnostics that start with a quoted type name also pass), and a call with wrong arguments. A typo in an import of
  another package or in an attribute of an existing type can pass `test-first`. `static-checks` catches it. See
  [contract 6](../../docs/contract.md#test-first-static-checks).
- A `.adlc/config.json` `staticChecks` entry always wins, also for a check without its marker. Use it for separate
  targets, for example `"python/mypy": "uv run --locked mypy packages/billing/src packages/shipping/src"`.
- When mypy is missing, `static-checks` refuses as `setup` with the next action, and `doctor` reports
  `pack-tools python: missing: mypy on PATH`. A missing tool is never a pass.

The pack has no format check and no linter check. Add your formatter and linter, such as Ruff, as repository checks with
`"kind": "format"` and `"kind": "lint"`. Both also run at `test-first`. A new test file that the configured Ruff check
refuses is refused at `test-first`. See
[repository checks](../../docs/configuration.md#repository-checks). For example:

```json
{
  "repositoryChecks": [
    { "name": "ruff-format", "kind": "format", "command": "ruff format --check {files}", "paths": ["**/*.py"] },
    { "name": "ruff-check", "kind": "lint", "command": "ruff check {files}", "paths": ["**/*.py"] }
  ]
}
```

With `uv.lock`, add `uv run --locked` before the Ruff command.

`init` writes the command for mypy when the root lock file names an environment manager. With `uv.lock`, it adds:

```json
{
  "staticChecks": {
    "python/mypy": "uv run --locked mypy"
  }
}
```

Without a lock file, the pack's command runs `mypy` from `PATH`. Activate the project's environment, or set the command
yourself.

## Workspaces

A `uv` workspace can test from the root and from each member. Set the root command and a focused command for each
member in `.adlc/config.json`:

```json
{
  "test": {
    "command": "uv run --locked pytest",
    "scopes": [
      { "paths": ["packages/billing/**"], "command": "uv run --locked pytest packages/billing" },
      { "paths": ["packages/shipping/**"], "command": "uv run --locked pytest packages/shipping" }
    ]
  }
}
```

- A change inside one member runs that member's command. A change to the root `conftest.py`, a root test,
  `pyproject.toml` or `uv.lock` runs the root command. See
  [scoped test commands](../../docs/contract.md#scoped-test-commands).
- The core derives no member scope for a `uv` workspace. Without `scopes`, every change runs the root command.
- A member command runs only the tests in that member. When root tests import the member, add their folder to the
  member's command, or leave out `scopes`.
- The configured commands win. The core does not change them.

## Mutation

Mutation changes the code of a run one small step at a time, and runs the test command on each mutant
([contract 6](../../docs/contract.md#mutation-outcomes)). The Python pack mutates the `.py` files that are code, not
tests or test support.

### Write tests during mutation

- Add or change tests in a test file that this run created at `test-first`, or in **new test files** named
  `test_*.py` or `*_test.py`. See [contract 6](../../docs/contract.md#mutation-tests-in-run-owned-files).
- A new file under `fixtures` or `helpers` is not a new test.
- Or explain intentional survivors in `.adlc/changes/{folder}/mutation.json`.

### What kills a mutant

| pytest result of a mutant | Outcome |
| --- | --- |
| The tests pass | `survived` |
| A test fails, also with an error that the code raised in the test | `killed` |
| Only collection, import or setup errors, such as a module that raises while it loads | `unviable`: no test ran, so this is no kill |
| The mutant does not compile | `unviable` |
| The tests run past the limit | `timeout` |

- The core reads the last line of pytest, such as `1 failed, 2 passed in 0.12s`. Keep it: a wrapper that prints more
  lines after pytest makes the core fall back to the syntax check.

### Related tests and the early stop

Mutation runs a smaller pytest command for each mutated file, when the selected command is a plain pytest command
([contract](../../docs/contract.md#mutation-related-tests)). `relatedPrefixes` and `related` in
[`pack.json`](pack.json) hold the form.

- The command is the selected pytest command with `-v --color=no --override-ini=console_output_style=classic -p
  no:cacheprovider`. pytest then prints one line for each test, such as `tests/test_refund.py::test_refund PASSED`.
- In a workspace, the command adds `--ignore=<folder>` for each member that cannot reach the mutated file. A member
  reaches it when it is the file's own member, or when its `pyproject.toml` lists that member, also through other
  members. The core reads `[project] dependencies`, `[project.optional-dependencies]` and `[dependency-groups]`.
- A member whose lists the core cannot read counts as one that reaches the file. The top folder is never left out.
- The selected command may keep `-q`, `-x` and the strict options after `pytest`. Any other word, such as a path or
  `-k`, gives no related command, and mutation runs the selected command.
- The run stops at the first `FAILED` line (`mutation.stopAt`). The core then runs that test alone to prove the kill
  ([contract](../../docs/contract.md#mutation-stopping-at-the-first-failed-test)).
- `-q` hides the test lines, so a command with `-q` runs to the end, without the early stop.

A member that imports another member without listing it in its `pyproject.toml` does not count as one that reaches the
file. Its tests then do not run on the mutant, and the mutant can survive. List every member that a member imports.

### Syntax check

The syntax check compiles each file with `compile()` in `python3 -I -B`. It runs no project code, imports no project
module and writes no bytecode. It uses the `python3` that is first on `PATH`, so activate the project's environment
when the project uses syntax that an older Python does not know.

### Bytecode and restoring the source

- Each mutant test run gets `PYTHONDONTWRITEBYTECODE=1` (`mutation.env` in [`pack.json`](pack.json)). Python checks a
  cached file only by the time and size of its source, and a mutant often has the size of the original. So no cached
  mutant can stand in for the restored source.
- The core writes each mutant with a newer time, and restores the source after each mutant. When the core stops during
  a mutant, a restore journal keeps the original source. See
  [contract 6](../../docs/contract.md#mutation-restoring-the-source).

### The rules

[`rules.json`](rules.json) is data only. It holds these mutations:

- comparison and equality swaps, `is` to `is not`, and `and` and `or` swaps;
- arithmetic, `//`, `%`, compound assignment, and decimal integer ±1;
- `True` and `False`, `return` values and early returns;
- removed `not`, and the negation of every `if`, `elif`, `while` and conditional expression condition.

Rule facts that the data cannot show:

- Only statements inside function bodies count as code. A changed import, module constant, class attribute, decorator,
  signature or module docstring alone gives no "changed code without mutants" report.
- The integer rules skip floats and integers that use `_`, `0x`, `0b` or `0o`.
- `+` and `*` also work on strings and lists. A mutant of them can raise an error in a test, not change a result.

### The grammar

`python.wasm` is the unchanged `tree-sitter-python.wasm` asset from
[tree-sitter-python v0.25.0](https://github.com/tree-sitter/tree-sitter-python/releases/tag/v0.25.0). The same file is
in the signed npm package `tree-sitter-python@0.25.0`. Its MIT licence is in [LICENSE](LICENSE). Its SHA-256 is
`16108b50df4ee9a30168794252ab55e7c93bfc5765d7fa0aa3e335752c515f47`. Verify it from this folder:

```sh
shasum -a 256 -c grammars.sha256
```

To update the grammar:

1. Download a release asset.
2. Verify its published provenance and checksum.
3. Record the version and checksum here and in [`grammars.sha256`](grammars.sha256).
4. Keep the grammar licence next to it.
5. Run the workspace tests.

## What the pack does not do yet

- **mypy only for type checking.** The pack runs no formatter or linter. Add Ruff or another tool, such as Black,
  Flake8 or Pyright, in `repositoryChecks` ([contract 11.1](../../docs/contract.md#repository-checks)).
- **mypy at `test-first` checks only its configured scope.** mypy runs at `test-first` when the run base configures
  it or an override sets it, and it checks the new test file only when its `files` scope or override holds that file.
  Its allow list lets code that does not exist yet pass, and `static-checks` catches typos later.
- **No switched build or parallel workers.** Mutation runs one mutant at a time, with the related command or the
  selected command.
- **Whole members at `build`.** pytest cannot list the tests that a changed source file reaches. With
  `test.selection` `"related"`, or `"auto"` when the plan leaves out a member, `build` narrows a pytest command to the
  changed test files only, such as `python3 -m pytest ./tests/test_refund.py` ([contract](../../docs/contract.md#related-test-selection)). A change to
  code runs the command with one `--ignore=<member>` for each workspace member that the change cannot reach. pytest
  writes JUnit results for that command, so `build` proves the tests of test-first from them. When the change reaches
  every member, or the core cannot read the members, the whole configured command runs.
- **Windows is not supported.** The step tests run only on Unix, and the related pytest command builds member paths
  with `/`. The on-request Windows suite still runs the Python cases that do not need Unix.
- **pytest only.** Another runner, such as `python -m unittest`, keeps the exit code at `build`, and `test-first` does
  not read its output.
- **Bytecode caches.** pytest writes `__pycache__/` folders when it runs the tests. Ignore them in `.gitignore`, or set
  `PYTHONDONTWRITEBYTECODE=1` for the runs. Mutant runs write none.
- **A file that skips each of its tests.** A test of test-first that marks all of its tests as skipped still needs one
  test that passed at `build`.

## Test it

The synthetic repositories are in [`conformance/packs/python`](../../conformance/packs/python):

- `workspace`: a `uv` workspace with two `src/` layout members, nested packages, a root `conftest.py`, a member
  `conftest.py`, root tests and member tests;
- `single`: one project with a `src/` layout;
- `mixed`: a Python API and a TypeScript web folder in one repository;
- `test-repo`: the mutation test repository, with a failing, a passing, a hollow and a strong test. The hollow test
  leaves survivors, and the strong test kills every mutant. `zones.py` raises while it loads when some of its mutants
  run, so the vectors show that an import error is no kill.

The tests need Python 3 with pytest, Ruff and mypy. [`scripts/python-tools.sh`](../../scripts/python-tools.sh) installs the tools that
CI uses into a new virtual environment. Then run:

```sh
cargo nextest run -p adlc-packs --test it python
```

CI runs the Python tests on Linux, and on macOS in the `python (macos-latest)` job of
[`ci.yml`](../../.github/workflows/ci.yml) when a pull request tests `adlc-packs` or the whole workspace. A push to
`main` runs every job. The on-request `ci:mac` macOS suite also runs the Python tests. Windows is not supported.

The mutation vectors are in [`python-test-repo.jsonl`](../../conformance/vectors/mutator/python-test-repo.jsonl). In
the test repository, run:

```sh
python3 -m pytest -q -p no:cacheprovider tests/test_strong.py
```
