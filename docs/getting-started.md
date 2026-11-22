# Try a first change

Use a small Rust or TypeScript repository and a small request. Allow about 15 minutes for setup with a binary;
a cold source build or the change itself can take longer. You need git, curl 7.54 or newer, the GitHub CLI (`gh`),
and OpenCode 2.x. OpenChamber can connect to that OpenCode server; install the plugin on the server, not in the client.
Use Node 24 and a TypeScript dev dependency for TypeScript projects, or the repository's Rust toolchain for Rust.
The [adapter notes](../adapters/opencode/README.md) describe its supported hooks. The recorded live check covers
OpenCode; a separate OpenChamber run has not been recorded.

You need push access to the repository. A fork is fine: clone your fork and use it as `origin`.
Work on a new branch, not the remote's default branch. The tool does not merge.

## 1. Put the binary on PATH

On macOS arm64 or Linux arm64/x64, build from this source checkout with stable Rust:

```sh
cargo build --release --locked
mkdir -p "$HOME/.local/bin"
cp target/release/adlc-next "$HOME/.local/bin/adlc-next"
export PATH="$HOME/.local/bin:$PATH"
```

Or download the pre-release [`v0.1.0-alpha.6`](https://github.com/mentimeter/adlc-next/releases/tag/v0.1.0-alpha.6)
from the [releases page](https://github.com/mentimeter/adlc-next/releases). Raw executables are named
`adlc-next-<version>-<target>`. The release workflow builds `aarch64-apple-darwin`,
`aarch64-unknown-linux-musl` and `x86_64-unknown-linux-musl`. Past releases may also contain an Intel Mac binary.
Intel Macs are not supported. On Apple silicon, the npm launcher requires arm64 Node, not x64 Node under Rosetta.
The macOS arm64 archive has a separate `SHA256SUMS.archives`; see the [tester guide](testers.md) for verification.
Download the matching executable and `SHA256SUMS` from the same release. In the download folder,
set `ASSET` to the exact downloaded filename, then check only that entry:

```sh
grep -F "  $ASSET" SHA256SUMS | shasum -a 256 --check
```

Continue only if the named file reports `OK`. On Linux, `sha256sum --check` can replace `shasum -a 256 --check`.
Run `chmod +x "$ASSET"`, then copy it to a folder on PATH as `adlc-next`.

## 2. Check the machine

In your repository, configure your normal GPG or SSH git signing key (`user.signingkey` and `gpg.format`).
Use an email address for that signing identity. GitHub must recognize its signatures for certification.
A key that needs a touch or passphrase for each signature gives stronger person approval.

Sign in for the pull-request step:

```sh
gh auth login
adlc-next doctor
```

Doctor installs or updates the user-level OpenCode plugin. Run it again: a healthy unchanged install ends in `OK`.
It also installs the `adlc-next-user-config` skill to view or change personal settings.
Prerequisite checks say `ok` or `missing`. Missing pieces name fixes; they do not prevent the install.
Read those lines even when the exit code is zero. Curl and config-folder checks may also print warnings.

Set `AI_GATEWAY_API_KEY` securely in the environment of the shell or app that starts OpenCode. Without it,
provider reviews cannot run and the gateway fallback is unavailable.

You can optionally configure the System One signals and chat-approval judge endpoint. Set `ADLC_JUDGE_URL` to the HTTPS
base, not the full endpoint URL, and `ADLC_JUDGE_API_KEY` securely in the same environment. For example, use
`https://openrouter.ai/api` with an OpenRouter key, or `https://api.typesafe.ai` with a TypeSafe key.
`ADLC_JUDGE_MODEL` defaults to `jev-latest`. A pinned judge ignores the endpoint. If a signal judge call fails, the judge
tries its configured cheap model through the gateway. Chat approval does not fall back. Without a usable signal judge,
the core adds uncertain signals conservatively, so more changes ask questions and need plan approval.

A GUI launch can have a different PATH and environment from your terminal. Set `ADLC_NEXT_BIN` to the absolute
binary path if needed. For existing-work reads and the core's pull-request client, `GH_TOKEN` takes priority over
`GITHUB_TOKEN`; if neither is set, the core can use your `gh` login. The core does not pass `GH_ENTERPRISE_TOKEN` or
`GITHUB_ENTERPRISE_TOKEN` to its `gh` fallback. For an Enterprise token supplied only through those variables, set
`GH_TOKEN` or `GITHUB_TOKEN` securely in the core's environment instead, or log in to that host with `gh`. Set
`ADLC_NEXT_GH` to the absolute `gh` executable path if the server cannot find it on PATH. For a GitHub Enterprise
origin, set `GITHUB_API_URL` to its API URL. An explicit `GITHUB_API_URL` selects the API even when its host differs
from origin. The pull-request gate uses its own token rules below. Installing in one OpenCode config folder does not
install in a different server's folder.

## 3. Prepare and commit repository settings

Install the repository's dependencies first: for example, `npm ci` with a package lock or `pnpm install` with pnpm.
Run its tests once. For Rust, build and run the test suite once too. Cold builds can consume a step's budget.

```sh
adlc-next init
```

Review `.adlc/config.json`. Init reports Rust and TypeScript packs and adds only missing `test`, `signing` and
`models` sections. It keeps every present value and never commits anything. If it finds both Cargo and package
tests, choose one and set `test.command`. Add that command yourself if none was found. If signing was skipped,
set `signing.emailDomain` to your signing identity's lowercase domain; GitHub noreply domains are not accepted.

Commit `.adlc/config.json` **before starting a run**. It is a trust-root file; changing it during a run adds checks.
If a run needs tests and has no test command, it asks after you commit the plan and before approval. Pick a
suggested command or type your own. The core commits only `.adlc/config.json` and shows the command in the
approval prompt. That commit still counts as a trust-root change.
If you gave the wrong command, edit and commit `.adlc/config.json` on the run branch in your terminal before
approving, then call `done` or `next`. The next approval prompt shows the corrected command.

Model strength lists can name alternatives in order. Packet-only roles skip models the catalogue reports missing when
an alternative is listed, and can try one more after a qualifying failure if time remains. A resolved pin does not fall back.
Doctor shows a known unlisted-model fallback for packet-only roles;
`log.jsonl` and `spend.jsonl` show the switches and calls. Repository-reading roles still use the harness.

In a TypeScript monorepo, define `typecheck:affected` in the root `package.json` to check only affected
packages. The TypeScript pack prefers it to the repo-wide check when its text and root package manager
settings match the run's base commit.
For a pnpm monorepo, you can also set the command explicitly in `.adlc/config.json`:

```json
{"staticChecks":{"typescript/typecheck":"pnpm run typecheck:affected"}}
```

Add `staticChecks` alongside your other settings. An explicit override wins over the auto-preference.
The script is only as safe as the files it reads.

## 4. Ask for a small change

In OpenCode, or in OpenChamber connected to that server, type:

```text
/adlc-next <request>
```

The agent plans, writes tests and code, and handles review. The core runs checks itself.
The session title shows the issue or request and the current step. `⏳` means the run is waiting for you.
After the pull-request step the title shows the PR number and whether the run is certified.
The first update replaces any title set before the run started. If you rename the session after the 30-second
auto-title grace period, the adapter keeps your title.
To turn off updates, run `adlc-next settings set session.titleRule ""`.

Answer questions when asked. When the plan needs your approval, OpenCode shows an approval prompt in the chat
that started the run. It lists the part of the plan you approve and links to the full spec.
Pick **Approve** to sign the plan with your git signing key, or **Change** to ask for edits.
You can also approve in a terminal:

```sh
adlc-next approve
```

Read the covered text before you approve. Agents cannot approve for you.
The covered text is the part of `spec.md` above its `---` line: why, what is done when, the choices you can see, and
what is out of scope. The Appendix below the line is for engineers. It says how the change is built and checked, and
the approval does not cover it.
Use `/adlc-next` with no request to resume. After certification, the run pushes its branch and opens a pull request.
Review it yourself; the tool never merges it.

## 5. Verify the pull request

Set `GITHUB_TOKEN` securely for verification, with access to the repository. The pull-request gate does not read
`GH_TOKEN`. Fetch the base and head commits, then replace the example refs, number and repository below:

```sh
adlc-next verify --base origin/main --head HEAD --pr 123 --repo owner/name --mode enforce
```

This verifies against trusted-base policy and updates the pull request's status comment. To inspect one local
statement chain instead, use `adlc-next verify --chain TICKET --mode enforce --repo owner/name`.

## If something stops

- **Binary missing or different:** put the intended binary first on PATH. Check the server's PATH, not just your shell.
- **Config folder mismatch:** unset `OPENCODE_CONFIG_DIR` or align it with doctor's install folder. Use an absolute
  `HOME` or `XDG_CONFIG_HOME` without `..`, then rerun `adlc-next doctor`.
- **Signing missing:** set `git config user.signingkey` and `git config gpg.format` for your key. A noreply email
  cannot supply the allowed signing domain. Do not turn off signing just to pass a check.
- **Gateway missing or unexpected approval:** pass `AI_GATEWAY_API_KEY` through to the OpenCode server and its children.
- **Authentication missing:** install `gh`, run `gh auth login`, and check push access to `origin`. If a separate
  `XDG_CONFIG_HOME` hides the login, set `GH_CONFIG_DIR` to its existing `gh` login folder in the server environment.
- **Pack tool missing (`pack-tools` or `setup`):** follow the printed fix from the repository root. For TypeScript,
  install the development dependencies (for example, `npm ci`). Call `done` again, or reply `retry` if the run is
  waiting for you.
- **Slow first test:** install dependencies and warm the test build before starting a fresh run.
- **Ref fetch refused:** use current git and check HTTPS access to the remote. Follow the fetch error's next action.
- **An agent stops in chat:** resume with `/adlc-next`; a chat message is not an answer to a core question.

See the [checkpoint lessons](checkpoints/m0.1.md#for-later-runs) and the [contract](contract.md) for the limits.
