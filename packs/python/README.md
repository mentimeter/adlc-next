# Python pack

The Python pack lets the core find, run and prove Python tests. It owns `.py` files. [`pack.json`](pack.json) lists
its file globs and its pytest form. The contract rules for every pack are in
[contract 11.1](../../docs/contract.md#111-language-pack).

[What the pack does not do yet](#what-the-pack-does-not-do-yet) lists its limits. Read them before you rely on a
Python run.

## Supported setups

| Part | Supported |
| --- | --- |
| Python | Python 3. CI tests with the Python 3 of the Linux runner. |
| Test runner | pytest. A unittest suite runs through pytest. |
| Environment | The project's own environment: `uv`, Poetry, PDM or an activated virtual environment. |
| Layouts | One project, a `src/` layout, nested packages and a `uv` workspace with several members. |
| Platforms | Linux. The macOS suite runs on request. Windows is not tested. |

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

The pack has three static checks. Each one runs only when the repository configures its tool at the run base
([contract 11.1](../../docs/contract.md#checks-that-the-repository-configures)). Not every Python project uses Ruff or
mypy, so the pack never assumes them.

| Check | Command | Runs when the root holds |
| --- | --- | --- |
| `python/ruff-format` | `ruff format --check --no-cache --force-exclude {files}` | a `[format]` table in `ruff.toml` or `.ruff.toml`, or a `[tool.ruff.format]` table in `pyproject.toml` |
| `python/ruff-check` | `ruff check --no-cache --no-fix --force-exclude --output-format=concise {files}` | `ruff.toml`, `.ruff.toml`, or a `[tool.ruff]` table or subtable in `pyproject.toml` |
| `python/mypy` | `mypy` | `files` in the `[mypy]` section of `mypy.ini`, `.mypy.ini` or `setup.cfg`, or in the `[tool.mypy]` table of `pyproject.toml` |

- The commands write no file. `--no-fix` turns off a `fix = true` setting, and `--no-cache` keeps `.ruff_cache` out.
  mypy keeps its cache in `.mypy_cache`, which holds its own `.gitignore`. The core refuses a check that changes the
  tree.
- Ruff checks the changed Python files. `--force-exclude` keeps the `exclude` settings for files that the command
  names. mypy checks the whole scope that its `files` setting names, not only the changed files.
- A check without its marker does not run. The `static-checks` instruction names it, and so do `doctor` and `init`.
  A change that adds the configuration turns the check on from the next run, because the core reads the run base.
- A `.adlc/config.json` `staticChecks` entry always wins, also for a check without its marker. Use it for separate
  targets, for example `"python/mypy": "uv run --locked mypy packages/billing/src packages/shipping/src"`.
- When a tool is missing, `static-checks` refuses as `setup` with the next action, and `doctor` reports
  `pack-tools python: missing: <tool> on PATH`. A missing tool is never a pass.

`init` writes the commands for you when the root lock file names an environment manager. With `uv.lock`, it adds:

```json
{
  "staticChecks": {
    "python/mypy": "uv run --locked mypy",
    "python/ruff-check": "uv run --locked ruff check --no-cache --no-fix --force-exclude --output-format=concise {files}",
    "python/ruff-format": "uv run --locked ruff format --check --no-cache --force-exclude {files}"
  }
}
```

Without a lock file, the pack's commands run `ruff` and `mypy` from `PATH`. Activate the project's environment, or set
the commands yourself.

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

## What the pack does not do yet

- **Ruff and mypy only.** Other tools, such as Black, Flake8 or Pyright, need a `repositoryChecks` entry
  ([contract 11.1](../../docs/contract.md#repository-checks)). The Python checks do not run at `test-first`.
- **No mutation.** The pack has no grammar and no mutation rules, so mutation does not mutate Python files. The mutation
  statement names them.
- **pytest only.** Another runner, such as `python -m unittest`, keeps the exit code at `build`, and `test-first` does
  not read its output.
- **Bytecode caches.** pytest writes `__pycache__/` folders. Ignore them in `.gitignore`, or set
  `PYTHONDONTWRITEBYTECODE=1` for the runs.
- **A file that skips each of its tests.** A test of test-first that marks all of its tests as skipped still needs one
  test that passed at `build`.

## Test it

The synthetic repositories are in [`conformance/packs/python`](../../conformance/packs/python):

- `workspace`: a `uv` workspace with two `src/` layout members, nested packages, a root `conftest.py`, a member
  `conftest.py`, root tests and member tests;
- `single`: one project with a `src/` layout;
- `mixed`: a Python API and a TypeScript web folder in one repository.

The tests need Python 3 with pytest, Ruff and mypy. [`scripts/python-tools.sh`](../../scripts/python-tools.sh) installs the tools that
CI uses into a new virtual environment. Then run:

```sh
cargo nextest run -p adlc-packs --test it python
```
