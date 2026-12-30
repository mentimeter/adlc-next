# Try a first change

This guide takes you from nothing to one pull request made by `adlc-next`.
Plan about 15 minutes for setup. The run itself takes 15 to 50 minutes.

The agent runs in [OpenCode](https://opencode.ai) or in [Claude Code](https://code.claude.com). Most steps are the
same for both. Where they differ, the step has a part for each.

Use a small repository and a small request for your first run.

## What you need

| Need | Details |
|---|---|
| A computer | macOS on Apple silicon, or Linux (x64 or arm64). Windows and Intel Macs are not supported. |
| Tools | git 2.39 or newer, curl 7.54 or newer and the [GitHub CLI](https://cli.github.com) (`gh`). The install script also needs `tar` and `sha256sum` or `shasum`. |
| An agent harness | [OpenCode](https://opencode.ai) 2.x, or [Claude Code](https://code.claude.com) with Node on `PATH`. |
| A repository | A Rust, TypeScript, Ruby, Python or Go repository on GitHub that you can push to. A fork is fine. |
| For TypeScript | Node 24, with `typescript` and `@types/node` as development dependencies. |
| For Rust | The repository's Rust toolchain. Add `rustfmt` and `clippy` with `rustup component add rustfmt clippy` if you declare them as `repositoryChecks`. |
| For Ruby | Ruby and Bundler. The pack names no linter; add RuboCop as a `repositoryChecks` check if your repository uses it. The [Ruby pack](../packs/ruby/README.md) lists what it does not check yet. |
| For Python | Python 3, pytest in the project's environment, and mypy when the repository configures it. The [Python pack](../packs/python/README.md) lists what it does not check yet. |
| For Go | Go 1.21 or newer, with `gofmt`. The [Go pack](../packs/go/README.md) lists what it does not check yet. |
| A signing key | A GPG or SSH key that signs your git commits, which GitHub shows as **Verified**. |

You can also use OpenChamber connected to an OpenCode server.
Install everything on the server, not in the client.

## 1. Install the binary

The [install script](../install.sh) downloads the newest release of `adlc-next`, installs it and runs doctor. Paste
this line into the agent's chat:

```text
Install adlc-next: run curl -fsSL https://raw.githubusercontent.com/mentimeter/adlc-next/main/install.sh | sh and tell me each "adlc-next:" line it prints.
```

You can also run the same command in a terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/mentimeter/adlc-next/main/install.sh | sh
```

What the script does:

- It installs the newest published release. Pre-releases count; drafts do not.
  - It downloads the archive for your computer, `adlc-next-<version>-<target>.tar.gz`, and `SHA256SUMS` from the
    [releases page](https://github.com/mentimeter/adlc-next/releases).
  - It installs only when the archive matches `SHA256SUMS`, holds only the file `adlc-next`, and that file prints
    `adlc-next <version>`.
  - It needs `curl`, `tar` and `sha256sum` or `shasum`. It does not need git or Rust.
  - When that release is already installed, it downloads nothing.
- Without a terminal it never asks a question, so an agent can run it.
- At the end, when no harness is set up, it offers `adlc-next setup`. In a terminal, setup asks which harnesses to set
  up. An agent gets a `next:` line with the harnesses that setup found, and asks you in its own way.
- It replaces the `adlc-next` that `PATH` finds. Without one, it installs a release into `~/.local/bin`.
  It never replaces a link or a folder at that path: it stops with exit code 7.
- When that folder is not on `PATH`, it prints the `export` line to add to your shell profile. `adlc-next setup` adds
  the line for you when it connects a harness. Until then, run the binary by its full path, as the script's last line
  shows.
- It never installs a release that is older than the installed core. To step back, use `/adlc-next-update` or
  `adlc-next update` in a terminal, which ask you first.
- Then it runs `adlc-next doctor`, which installs the OpenCode plugin.
- Its last lines start with `adlc-next:`, one fact on each line. The line `adlc-next: next:` says what to do next.
- You can stop it at any time. The installed binary stays the old one or becomes the new one, never part of one, and
  no temporary file stays. Run the script again to finish.

The script itself comes from `main`, and it installs the newest published release.

| Exit code | Meaning |
|---|---|
| 0 | Installed, and doctor ran without an error. |
| 1 | Another error, such as no writable temporary folder. |
| 2 | The script got an argument, or `ADLC_REF` is not a valid name. |
| 3 | This computer is not supported, or the newest release has no download for it. |
| 4 | A tool is missing: `curl`, `tar` or a SHA-256 tool for a release. For `ADLC_REF`: git, cargo or rustc is missing or does not run, or Rust is too old. |
| 5 | The repository has no published release, or `ADLC_REF` names no branch, tag or full 40-character commit. |
| 6 | The script cannot reach the repository or the GitHub API. |
| 7 | The download, its check, the build or the install failed, or the target is a link or a folder. The installed binary did not change. |
| 8 | `adlc-next doctor` failed. The new binary is installed. |
| 9 | The release or the build is older than the installed core. The installed binary did not change. |
| 130, 143 | Stopped by Ctrl-C or `SIGTERM`. Run the script again. |

**Restart OpenCode once after the first install.** OpenCode loads the plugin only when it starts. A restart ends the
chat sessions, so do it yourself, not through the agent. The script prints the restart command for your computer.

- **OpenCode in a terminal.** Quit `opencode`, then start it again.
- **OpenChamber.** Stop the app and its background server. The server keeps running after a normal quit. On macOS,
  the script prints one command that quits the app, stops the servers and opens the app again.
- **OpenChamber without `opencode` on `PATH`.** Setup finds OpenCode by its config folder. If it does not, run
  `adlc-next setup opencode`, then restart OpenChamber.

<details>
<summary>Download a release instead</summary>

Download a pre-release from the [releases page](https://github.com/mentimeter/adlc-next/releases).
For releases that provide archives for all supported computers, pick the archive for your computer:

| Computer | Archive name ends with |
|---|---|
| macOS, Apple silicon | `aarch64-apple-darwin.tar.gz` |
| Linux, arm64 | `aarch64-unknown-linux-musl.tar.gz` |
| Linux, x64 | `x86_64-unknown-linux-musl.tar.gz` |

Download `SHA256SUMS` from the same release. In the download folder, replace `VERSION` and the target below
with the exact archive name you downloaded:

```sh
ASSET=adlc-next-VERSION-aarch64-apple-darwin.tar.gz
grep -F "  $ASSET" SHA256SUMS | shasum -a 256 --check
```

Continue only if the check prints `OK`. Extract into a new folder and install the executable:

```sh
work=$(mktemp -d) && (
  trap 'rm -rf -- "$work"' EXIT
  tar -xzf "$ASSET" -C "$work" &&
    mkdir -p ~/.local/bin &&
    install -m 755 "$work/adlc-next" ~/.local/bin/adlc-next
) && export PATH="$HOME/.local/bin:$PATH"
```

The published `v0.1.0-alpha.6` release instead provides raw files for all three computers. Pick the raw file for your computer:

| Computer | File name ends with |
|---|---|
| macOS, Apple silicon | `aarch64-apple-darwin` |
| Linux, arm64 | `aarch64-unknown-linux-musl` |
| Linux, x64 | `x86_64-unknown-linux-musl` |

For that release, download `SHA256SUMS` from the same release. Then, in the download folder, check the raw file and install it:

```sh
ASSET=adlc-next-0.1.0-alpha.6-aarch64-apple-darwin   # replace with the exact file name you downloaded
grep -F "  $ASSET" SHA256SUMS | shasum -a 256 --check
```

Only if the check prints `OK`, install the raw file:

```sh
mkdir -p ~/.local/bin
install -m 755 "$ASSET" ~/.local/bin/adlc-next
export PATH="$HOME/.local/bin:$PATH"
```

Alternatively, for the macOS archive in `v0.1.0-alpha.6`, download it and `SHA256SUMS.archives` from that release.
Check the archive in the download folder:

```sh
ASSET=adlc-next-0.1.0-alpha.6-aarch64-apple-darwin.tar.gz
grep -F "  $ASSET" SHA256SUMS.archives | shasum -a 256 --check
```

Only if the check prints `OK`, use the archive extraction and installation block above. On Linux, you can use
`sha256sum --check` instead of `shasum -a 256 --check`. `adlc-next setup` adds the folder to your shell startup
file when it connects a harness, so that new terminals find the binary.

> **macOS may block the binary.** The binary is not signed by Apple. After you verify the download, remove the
> quarantine flag: `xattr -d com.apple.quarantine ~/.local/bin/adlc-next`.

</details>

### Update later

Use one of these ways to install the newest published release:

| Way | What it installs |
|---|---|
| Type `/adlc-next-update` in the chat | The newest release, or the release that you name: `release v1.2.3`. In OpenCode, only your click on ADLC's confirmation page installs it. In Claude Code, the agent runs `adlc-next update` for a release. |
| Run `adlc-next update` or `adlc-next update <tag>` in a terminal | The newest release, or the release that the tag names. See below. |
| Paste the install line into the chat again, or run the script again | The newest published release. When that release is installed already, the script downloads nothing and runs doctor. |

After an update, running OpenCode sessions switch to the new core on their next `adlc_next` call, when their plugin
can reload. Restart OpenCode once in these cases:

- The session started before the first plugin install. OpenCode loads plugins only when it starts.
- The session started with an older plugin that cannot reload. Doctor then prints
  `plugin: updated, restart OpenCode once`.

In Claude Code, start a new session after an update.

**The confirmation page.** It shows the executable, what it installs and how ADLC checks it. It builds the exact
commit that it shows.

**`adlc-next update`.** In a terminal, it lets you pick one of the newest releases and asks before it installs.
Without a terminal, such as in the agent's shell, it installs the release that the command names, for example
`adlc-next update <tag>`, without a question. It refuses a core older than the running one. Then run the command in a
terminal, or type `/adlc-next-update release <tag>` in an OpenCode chat.

- A release install checks the download.
- Each install replaces the binary, removes the idle worktrees that the tool made for the repository you are in, and
  runs doctor. A worktree with changes, unpushed commits or an open run stays.

An npm install updates through npm: run `npm install -g @mentimeter/adlc-next` again, then `adlc-next doctor`.

<details>
<summary>Build from source (development)</summary>

To build a branch, a tag or a commit from source, set `ADLC_REF`, for example:

```sh
curl -fsSL https://raw.githubusercontent.com/mentimeter/adlc-next/main/install.sh | ADLC_REF=<commit> sh
```

- A build needs git, and Rust 1.95 or newer from [rustup](https://rustup.rs). The first build takes 3 to 5 minutes.
- It never installs Rust. When git, cargo or rustc is missing or too old, it prints the command that installs it,
  and stops.
- Without an `adlc-next` on `PATH`, it installs a build into `~/.cargo/bin`.
- With `ADLC_REF`, the script builds whatever that ref holds when you run it. To build a commit that you checked, set
  `ADLC_REF` to that commit.
- It never installs a build that is older than the installed core. To update a build of `main`, run
  `adlc-next update main` in a terminal, or set `ADLC_REF=main`.

In a clone of this repository, with stable Rust:

```sh
cargo build --release --locked
install -m 755 target/release/adlc-next ~/.local/bin/adlc-next
```

To try a branch, a pull request or a local clone, use `/adlc-next-update` with `main`, `branch <name>`, `pr <number>`
or `local <path>`, or run `adlc-next update main` with another branch name in a terminal.

- A branch build needs Rust. Its version line names the branch, the commit and the commit time.
- To try a branch in the terminal picker, type its name in the `Build from a branch:` field.
- The confirmation page builds the exact commit that it shows. For a branch, a pull request or a local clone, it warns
  that the code may not be reviewed. For a local clone, it also lists the uncommitted files that the build leaves out.

</details>

## 2. Set up signing and keys

**Signing.** You sign each plan that you approve with your normal git signing key.
GitHub must show your signed commits as **Verified**.

1. Set `user.signingkey` and `gpg.format` in git for your key.
2. Add the public key to GitHub as a **signing key**. An SSH authentication key alone is not enough.
3. Set `user.email` to an email address that is verified on your GitHub account. A GitHub `noreply` address does not
   work.

A key that needs a touch or a passphrase for each signature is safer. Then no other program can approve in your name.
[Signing keys](signing-keys.md) shows how to set one up.

**GitHub.** Sign in with the GitHub CLI:

```sh
gh auth login
```

## 3. Set up your harness and run doctor

`adlc-next setup` connects ADLC to your agent harnesses. The install script offers it when no harness is set up.

```sh
adlc-next setup                       # finds OpenCode and Claude Code, and asks for each one
adlc-next setup claude-code opencode  # sets up the named harnesses, without asking
adlc-next setup --detect              # prints what setup finds, and changes nothing
```

- **OpenCode.** Setup installs the plugin and its skills, including the `adlc-next` skill in the shared agent skills
  folder `~/.agents/skills/adlc-next/`. Restart OpenCode once.
- **Claude Code.** Setup installs the hooks, the `/adlc-next-update` command, the `adlc_next` MCP tool, and the
  `adlc-next`, `adlc-next-report-issue` and `adlc-pr-artifact` skills. Claude Code loads
  hooks only when a session starts, so run setup in a terminal before you start the session. For a cloud session,
  which you cannot restart, see [cloud sessions](../adapters/claude-code/README.md#cloud-sessions).
- **`PATH`.** When no shell finds `adlc-next` by name, setup adds its folder to your shell startup file, for
  example `~/.zshenv` for zsh. Setup names the file. Open a new terminal to use it. With zsh or fish, the agent's
  shell finds `adlc-next` too. With bash or sh it may not, but the adapters still find the binary.

Setup records each harness in your personal settings file. Doctor and `adlc-next update` then keep exactly those
harnesses current. `setup` sets up the machine; `adlc-next init` sets up a repository.

### Run doctor

In your repository, run:

```sh
adlc-next doctor
```

Doctor updates the adapters of the harnesses that you set up, and only those. It also installs Tab completion for
your shell: zsh, bash or fish. Then it checks your machine.

- Run doctor a second time. A healthy install ends with `OK`.
- Read every line. A missing prerequisite or pack tool prints `missing` and a fix, but doctor still exits with zero.
  A `covers: warning:` line names a pack check and a whole-project repository check that compile the same code; add
  `"covers": ["<pack check key>"]` to the repository check. `kept-builds:` lines list the build folders that ADLC
  keeps in the system temporary folder.
- Restart OpenCode once when doctor prints `plugin: installed` or `plugin: updated, restart OpenCode once`. After
  `plugin: updated`, running sessions switch on their next `adlc_next` call, without a restart.
- In Claude Code, ask the agent to run `adlc-next doctor`. Check three lines: `harness: claude-code`,
  `claude-code-hooks: ok` and `claude-code-session: ok`. If `claude-code-session` says `missing`, the session started
  before the hooks. Start a new session.

[Troubleshooting](troubleshooting.md#read-doctors-output) explains each line.

## 4. Prepare the repository

Install the repository's dependencies and run its tests once. For example, run `npm ci` and then `npm test`.
A cold first build can use up a step's time budget.

Then add the `adlc-next` settings:

```sh
adlc-next init
```

Init writes `.adlc/config.json`. It finds your test command and signing settings. It writes no model settings: the built-in models apply, and you can choose model families with `models.families`.
It adds only the settings that are missing, and it never commits anything.

Open `.adlc/config.json` and check it:

- `test.command` must run your tests. Init skips it when it finds no test command, or more than one. Then add it
  yourself: `"test": {"command": "npm test"}`. If a run needs tests and the command is missing, the run asks you for
  it at `plan` and commits your answer.
- The language packs name no formatter and no linter. Add your format and lint checks to `repositoryChecks` with
  `"kind": "format"` and `"kind": "lint"`. For example, for Rust:

  ```json
  { "repositoryChecks": [
      { "name": "format", "kind": "format", "command": "rustfmt --check --edition 2024 {files}", "paths": ["**/*.rs"] },
      { "name": "clippy", "command": "cargo clippy --offline --all-targets -- -D warnings", "covers": ["rust/check"], "paths": ["**/*.rs", "**/Cargo.toml", "Cargo.lock"] } ] }
  ```

  `covers` marks a check that replaces a pack check, such as `rust/check`, so ADLC does not run both.

  [Configuration](configuration.md#repository-checks) shows examples for Ruby and Python.
- If init skipped signing, add `"signing": {"mode": "git", "emailDomain": "example.com"}` with the domain of your
  signing email, in lowercase.

Init can also add lines to `.gitignore`, so that git keeps the run files in `.adlc/changes/`.

**Commit `.adlc/config.json`, and any `.gitignore` change, before you start a run.** A change to the config during a
run adds extra checks.

## 5. Ask for a change

Make a new branch. Do not work on the default branch.

- Do not name the branch `adlc` or put it under `adlc/`. Those names belong to the
  [branch mirror](contract.md#the-branch-mirror), so `start` can refuse on them.
- Use a full clone. In a shallow clone, run `git fetch --unshallow origin` first.

Then, in OpenCode or Claude Code, type:

```text
/adlc-next <request>
```

Say what to change and how you will know it is done. For example:

```text
/adlc-next Make the --name flag of the greet command optional. Done when greet without --name prints "Hello, world".
```

While the run works:

- The session title shows the phase and the change, such as `P4 Build · Make --name optional`. `⏳` means the run
  waits for you, and the title says for what. Subagent sessions name their work, such as `P3 Test · Write tests`.
- Answer questions in the prompt that the chat shows. For plan approval, you can also reply in chat.
- If the chat stops, or you close the harness, type `/adlc-next` on the same branch to continue.

## 6. Approve the plan

Some changes need your approval, for example sensitive code, changes to CI or agent instructions, and unclear
requests.
For these, the agent shows the plan once in the chat. Under OpenCode, the full `spec.md` also opens in your editor,
and a prompt shows the plan's title and a short summary of the plan. When the plan lists a file that needs
approval, such as `AGENTS.md`, the prompt says so, and your approval covers the edit. When the build raises a signal
that your first approval did not cover, the prompt asks again, says why the approval reopened, and links a file that
shows the change.
Under Claude Code, reply in the chat in your own words, and the agent relays them, unless the base closes chat
approval.

1. Read the plan in the chat. You approve all of `spec.md` above the `---` line:
   - **Intent**: why the change is needed.
   - **Done when**: how you will know it is done.
   - **Behavior choices**: the choices you can see, if any.
   - **Out of scope**: what the run does not change.
   - **Known gaps**, **Quality repairs**, **Changed tests** and **Outside states**, when the plan has them.
2. Pick **Approve** in the prompt, or reply `approve` in chat. ADLC signs the plan with your git key.
   Pick **Change** or ask for edits in chat to change the plan. After a change, the chat shows only what changed.

As a last route, you can approve in a terminal. The command shows the plan and asks you to type `approve`:

```sh
adlc-next approve
```

The agent relays your approval; it does not decide for you. The part of `spec.md` below the `---` line is for engineers.
Your approval does not cover it.

## 7. Review the pull request

After the checks pass, ADLC signs a certificate and pushes the branch. The agent opens a pull request.

`adlc-next` never merges. Review the pull request yourself, as you would review a colleague's work.

## Optional: verify pull requests in CI

The pull request gate checks the certificate of a pull request. `adlc-next init --verify-ci` adds a workflow that runs
it on each pull request: `.github/workflows/adlc-verify.yml`. Init never overwrites the file when it is there.

Init pins the newest published release that has the Linux archive
`adlc-next-<version>-x86_64-unknown-linux-musl.tar.gz` and `SHA256SUMS`. It lists the releases with your GitHub token
(`GH_TOKEN`, `GITHUB_TOKEN` or `gh auth login`). When no release has both files, init writes nothing and tells you to
publish a release first.

**The job installs `adlc-next` from a public release.** It downloads the release with the repository's own
`GITHUB_TOKEN`, and that token can read a release of another repository only when the release is public. For a private
release, replace the install step with another way to put the binary in `$RUNNER_TEMP/adlc-bin`. `adlc-next doctor`
prints a `verify-ci` line that warns when the pinned release does not have the archive.

The workflow does these steps:

1. It downloads the pinned `adlc-next` release, with `SHA256SUMS` from the same release. It checks the archive against
   `SHA256SUMS` and its provenance attestation before it runs anything. When the release has no attestation, it
   prints one line and continues with the checksum check.
2. It checks out the base commit of the pull request and fetches the head commit. It never runs a file from the head.
3. It runs `adlc-next verify` and posts one status comment on the pull request.

The gate reads its mode from `gate.mode` in the base branch's `.adlc/config.json`. Without that key, and without an
organisation policy that sets a mode, the mode is `warn`: the gate reports and does not fail. To make the gate fail a
pull request, set `"gate": {"mode": "enforce"}` in that file.

**The pull request that the gate checks must not be able to change the workflow.** The template keeps to these rules:

- It runs on `pull_request_target`, so GitHub reads the workflow from the repository's own branch, never from the pull
  request. Do not change the trigger to `pull_request`.
- In a public repository, GitHub blocks `pull_request_target` by default, and the run ends with **Startup failure**.
  Add a repository Actions policy that allows `pull_request_target` for `.github/workflows/adlc-verify.yml` only. See
  [the default policy for `pull_request_target`](https://gh.io/securely-using-pull_request_target#default-policy-for-pull_request_target).
  A private or internal repository does not need it.
- It reads the policy from the base commit, and it never checks out or runs the head of the pull request.
- Its default permissions are empty. The job gets only `contents: read`, `pull-requests: write`, `checks: read` and
  `statuses: read`.
- It pins each action to a full commit SHA, and the `adlc-next` release to one version.

To make the check block a merge:

1. Commit the workflow to the default branch. A pull request that adds it does not run it. In a public repository,
   add the Actions policy above.
2. Open a pull request, so that the check runs once and GitHub knows its name.
3. In the repository settings, open **Rules**, then **Rulesets**. Add a branch ruleset for the default branch.
4. Turn on **Require status checks to pass**. Add the `adlc-next verify` check.
5. Protect the workflow file too: require a pull request review for changes to `.github/workflows/`, for example with
   a code owner for that folder.
6. Set `"gate": {"mode": "enforce"}` in `.adlc/config.json` on the default branch.

To update the pinned release, change `ADLC_NEXT_VERSION` in the workflow, or remove the file and run
`adlc-next init --verify-ci` again. You can also set `ADLC_NEXT_SHA256` to the archive's SHA-256, so that
the job checks the archive against that value as well.

When the gate reports `newer-writer`, the installed release is older than the `adlc-next` that wrote the run's
statements. Update `ADLC_NEXT_VERSION` to a release that reads the data, or publish a release that reads it.

To run the gate yourself, use the binary built from your base branch, in a clone with the full history:

```sh
adlc-next verify --base origin/main --head HEAD --pr 123 --repo owner/name --mode enforce
```

`--mode` applies only when neither an organisation policy nor `gate.mode` in the base branch's `.adlc/config.json`
sets a mode. It needs `GITHUB_TOKEN` with read access to the repository and write access to pull requests.
See [how it works](how-it-works.md#the-pull-request-gate) for what it checks.

## Disable or uninstall

Run `adlc-next disable` to remove the adapters of every harness that is set up, or `adlc-next disable claude-code` or
`opencode` for one. It records them as off; your settings and run data stay. Disabling is not `stop` and does not stop
an existing run. Doctor and update leave a harness that is off alone. Run `adlc-next setup` to turn it back on.

Run `adlc-next uninstall` to remove every adapter and the harness record. Your settings and run data stay. On a terminal,
it asks whether to remove the binary: enter `y` or `yes` to remove it. The default is no.

Without a terminal, uninstall keeps the binary. For a package-managed binary, it uses the package manager when safe,
or gives removal instructions instead. These commands preserve unrelated files.

Restart OpenCode, and start a new Claude Code session, after setup, disable or uninstall. Existing sessions may continue with the loaded integration
until the restart. If OpenCode reads a different config folder from doctor's install folder, align the folders first.

## Useful commands

| Command | What it does |
|---|---|
| `adlc-next status` | Shows where the run is and who it waits for. |
| `adlc-next dashboard` | Shows a live view of your runs and which ones wait for you. Press `q` to leave. `--once` prints a table. |
| `adlc-next approve` | Signs the plan of the open run. |
| `adlc-next stop` | Stops the open run on this branch. Type `stop` to confirm. |
| `adlc-next resume` | Resumes the stopped run on this branch at its stopped step. Type `resume` to confirm. |
| `adlc-next report` | Prints a diagnostic bundle, with secrets removed, for a bug report. |
| `adlc-next artifacts` | Writes the run's pull request pages again into its run folder, so you can read them. `--publish` also publishes them on the run's pull request, and asks before it links the run report from the description. Add `--yes` to skip the question. |
| `adlc-next settings` | Shows your settings. See [configuration](configuration.md). |
| `adlc-next completion zsh` | Prints the Tab completion script for zsh. Use `bash` or `fish` for those shells. |

## Next steps

- If a run stops, see [troubleshooting](troubleshooting.md).
- To change settings, see [configuration](configuration.md).
- To understand the parts of the system, see [how it works](how-it-works.md).
