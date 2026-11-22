# Tester guide

This page is for the first testers, on macOS with Apple silicon, in OpenCode or OpenChamber. For more detail, see
[getting started](getting-started.md) and [the contract](contract.md).

## What it is and what to expect

adlc-next takes a code change from your request to a pull request. An AI agent does the work. A core program checks
each step and runs the checks itself.

- It is an early pre-release. Expect rough edges and refusals. Your reports decide what we fix first.
- A run takes 15 to 50 minutes. You answer a few questions and approve the plan; the agent does the rest.
- It opens a pull request. It never merges. You review and merge it yourself.

## Install the latest pre-release

The repository is private for now, so you need read access to it. If the
[releases page](https://github.com/mentimeter/adlc-next/releases) shows a 404, ask the maintainer for access.

Download the newest pre-release and its `SHA256SUMS` with the GitHub CLI, then check the download. If a flag is
unknown, update `gh` first (`brew upgrade gh`).

```sh
TAG=$(gh release list --repo mentimeter/adlc-next --exclude-drafts --limit 1 --json tagName --jq '.[0].tagName')
ASSET="adlc-next-${TAG#v}-aarch64-apple-darwin"
mkdir -p ~/Downloads/adlc-next && cd ~/Downloads/adlc-next
gh release download "$TAG" --repo mentimeter/adlc-next --clobber --pattern "$ASSET" --pattern SHA256SUMS
grep -F "  $ASSET" SHA256SUMS | shasum -a 256 --check
```

Go on only if the last line ends in `OK`. If you downloaded both files in a browser instead, set `ASSET` to the
binary's file name and run the `grep` line in that folder. Browser downloads can carry a quarantine attribute; after
verifying and trusting the release, you can remove it with `xattr -d com.apple.quarantine "$ASSET"`. The binary is
unsigned, so macOS may still block it. Then put the binary on PATH as `adlc-next`:

```sh
mkdir -p ~/.local/bin
install -m 755 "$ASSET" ~/.local/bin/adlc-next
export PATH="$HOME/.local/bin:$PATH"
adlc-next --version
```

Some releases also provide `adlc-next-<version>-aarch64-apple-darwin.tar.gz` and `SHA256SUMS.archives`.
Check that archive against its separate manifest before extracting it. It contains an executable named `adlc-next`.
A browser download can add macOS quarantine to the archive or extracted file. The binary is unsigned, so macOS
may still block it; do not expect it to launch from Finder. Remove quarantine only after you trust and verify the
release, and follow macOS security prompts if needed.

Add the `export` line to `~/.zshrc` so new shells find it. If macOS blocks an installed copy, run
`xattr -d com.apple.quarantine ~/.local/bin/adlc-next`. To update later, run both blocks again, then run
`adlc-next doctor` in your repository and restart OpenCode or OpenChamber.

## Run doctor

Go back to your repository (`cd` into it) and run doctor there:

```sh
adlc-next doctor
```

Doctor installs or updates the OpenCode plugin, the report skill and the settings skill.
**Restart OpenCode or OpenChamber** after that.
If OpenChamber connects to an OpenCode server on another machine, install and run doctor there. Run doctor again.
A final `OK` means the plugin and both skills are current. Missing prerequisites still exit zero, so read every
line. Use the `adlc-next-user-config` skill to view or change personal settings.

| Line | What it means | How to fix it |
|---|---|---|
| `doctor:` | Doctor stopped (exit 1). | Follow the fix it prints. |
| `plugin:` | The plugin folder. | Nothing to do. |
| `skill:` | The report skill's status and path. | Nothing to do. |
| `settings-skill:` | The installed personal settings skill. | Nothing to do. |
| `opencode: warning:` | OpenCode reads another config folder. | Unset the variable it names, then rerun doctor. |
| `binary:` | The `adlc-next` that this shell finds. | Nothing to do. |
| `curl:` | The curl version. | On a warning, install a newer curl. |
| `git-signing:` | A git signing key is set. A `note:` line is information only. | See below. |
| `gateway:` | `AI_GATEWAY_API_KEY` is set in this shell. | See below. |
| `gh-auth:` | The GitHub CLI is signed in. | Follow the printed `GH_CONFIG_DIR` advice or run `gh auth login`. |
| `run-documents:` | Run records under `.adlc/changes/` can be committed. | Follow the fix it prints. |
| `static-check …` | The command each detected pack check selects, and where it comes from. | If it differs from what you expect, check the repository settings and the committed root script. |
| `models:` | The models settings in `.adlc/config.json` cannot be read. | Follow the fix it prints. |
| `model …` | The model each role uses, with any known fallback. | Check the named model if it differs from what you expect. |
| `judge-endpoint:` | The judge endpoint URL or key is missing. | Set both `ADLC_JUDGE_URL` and `ADLC_JUDGE_API_KEY`, or unset the other. |
| `signing: note:` | Another process could approve with a silent key. | Optional: use a key that needs a touch. |

**Signing.** Doctor checks only that a key is set. GitHub must also recognise it with your company email:

- Set `git config --global user.email` to your company email, and verify that email on your GitHub account.
  Inside the repository, `git config user.email` must print it too; a repository setting wins over the global one.
- Add the public key to GitHub as a **signing key**. For SSH keys, an authentication key alone is not enough.
- If your recent commits show **Verified** on GitHub with your company email, you are set.

**Gateway key.** Set `AI_GATEWAY_API_KEY` in the environment of the shell or app that starts OpenCode, not just in the
terminal where you run doctor. An app started from the Dock may not see your shell profile. Starting it from a
terminal where the key is set works. Without the key, provider reviews and the gateway fallback are unavailable.
You can set `ADLC_JUDGE_URL` and `ADLC_JUDGE_API_KEY` for the System One signals and chat-approval judge endpoint.
Set `ADLC_JUDGE_URL` to the HTTPS base, not the full endpoint URL. Use `https://openrouter.ai/api` with an OpenRouter
key, or `https://api.typesafe.ai` with a TypeSafe key. Optionally set `ADLC_JUDGE_MODEL`;
it defaults to `jev-latest`. A pinned judge wins. If no judge can answer, the core adds uncertain signals conservatively. If `/adlc-next` cannot start the core, the app does not see your PATH: set `ADLC_NEXT_BIN` to the
binary's absolute path in the app's environment.
See [if something stops](getting-started.md#if-something-stops) for more.

## The repository is already set up

The maintainer sets up the monorepo that most testers work in. Do not run `adlc-next init` there. Its
`.adlc/config.json` on the default branch has `test` and `signing` sections once it is ready. If they are missing,
tell the maintainer. Run init only in a repository nobody has set up yet; follow
[step 3 of getting started](getting-started.md#3-prepare-and-commit-repository-settings).

If a run needs tests and no command resolves, it asks for one before approving the plan. The core commits
your answer and shows the command for approval. In an older run already at `test-first`, follow the refusal:
add the missing command and commit only `.adlc/config.json`. If the run handed over, answer `retry`, then call
`done test-first`.

Before your first run, install dependencies (`pnpm install`) and run the tests of the package you plan to change once.
A cold first build eats into a step's time budget.

In a TypeScript monorepo, the pack prefers a root `typecheck:affected` script over the repo-wide check if its text
and root package manager settings match the run's base commit. Ask the maintainer to commit it before your run,
or to add an explicit override to `.adlc/config.json`, for example in a pnpm monorepo:

```json
{"staticChecks":{"typescript/typecheck":"pnpm run typecheck:affected"}}
```

The override wins if both are set. A script is only as safe as the files it reads.

## Daily use

1. Start a new branch from an up-to-date default branch. Do not start a run on the default branch. If the earlier
   tool's enforcement is on with an open ticket, turn enforcement off first: it refuses adlc-next's calls.
2. In OpenCode or OpenChamber, type `/adlc-next <request>`. Say what to change and how you will know it is done.
   Mention any repository rule the agent must follow, such as a pull request title format.
3. Answer questions in the prompt the chat shows. A plain chat message is not an answer.
4. When a **Plan approval** prompt appears, read the plan. Pick **Approve**, or type `approve` or `approved` inside
   the prompt, to sign it with your git key. Pick **Change** to ask for edits. If you approve in other words, the
   tool asks a model whether your answer is a clear yes. Typing `approve` in regular chat does not sign the plan.
   You can also run `adlc-next approve` in a terminal.
5. The run writes tests, builds, checks and reviews, then opens a pull request. Review it and merge it yourself.
6. If the chat stops or you closed the app, type `/adlc-next` on the same branch to resume.
7. `adlc-next dashboard` in a terminal lists your runs and shows which ones wait for you.
8. `adlc-next stop` in a terminal, on the run's branch, stops its open run. Type `stop` to confirm.

The session title shows the issue or request, the live step, and `⏳` while waiting for you. After the pull-request
step it shows the PR number and whether the run is certified. Renamed titles stay after the first 30 seconds of
automatic titling. To turn off updates, run `adlc-next settings set session.titleRule ""`.

## Going back to the earlier tool

You can go back to the earlier tool at any time. adlc-next does not change it, and both can stay installed.
Stop any open adlc-next run first with `adlc-next stop`. Use separate branches for the two tools; see
[next to the earlier process tool](../adapters/opencode/README.md#next-to-the-earlier-process-tool) for why.

To uninstall, remove the folder that doctor's `plugin:` line names (usually `~/.config/opencode/plugins/adlc-next`)
and the skill's folder (usually `~/.config/opencode/skills/adlc-next-report-issue`). Then restart OpenCode or
OpenChamber. You can also delete `~/.local/bin/adlc-next`.

## When something breaks

In OpenCode or OpenChamber, type `@adlc-next-report-issue` to load the skill, or ask to report a problem.
It asks what you expected and what happened, shows you the full issue, and files it only when you agree.

To report it yourself, open a [tester report](https://github.com/mentimeter/adlc-next/issues/new?template=tester-report.md)
or send a Slack DM to the maintainer. Say what you asked for, what you expected, and what happened. Run
`adlc-next report` on the run's branch to get the run id, step, refusal and versions to paste.
This repository will become public, issues included. Do not paste secrets, private code or customer data in an issue;
send those by DM.

## Known limits

- Windows is not supported yet.
- Only Rust and TypeScript language packs exist.
- A step's checks share a time budget. A slow full test run counts against it and can refuse the step. Smaller
  requests in one package fit best. See [the step budget](contract.md#72-for-the-agent).
- adlc-next does not manage worktrees yet. Keep one run per branch.
