# Troubleshooting

When the core refuses a step, it names the next action. Read it first.
This page covers the problems that people meet most often.

## A run stopped

| What you see | What to do |
|---|---|
| The agent stops in the chat. | Type `/adlc-next` on the same branch. The run continues from the open step. |
| The run waits for you (`⏳` in the title). | Answer in the prompt that the chat shows. For plan approval, you can also reply in chat. |
| A step ran out of time. | Install dependencies and run the tests once before a run. Cold builds use up the time budget. Smaller requests fit best. |
| A pack tool is missing (`pack-tools` or `setup`). | Follow the printed fix in the folder it names, or in the repository root when it names none. For TypeScript, run `npm ci` or your package manager's install. Then call `done` again, or reply `retry` if the run handed over to you. |
| The agent says a rule stops it from calling `done`. | The checks at `done` are the core's own runs. Rules about what the agent runs locally do not apply to them. Tell the agent to call `done`. |
| A command is denied in a step. | Run the program as a plain call from inside the worktree, without `bash -c`, `env` or another wrapper. Put longer code in a script file. |
| A fetch of refs is refused. | Update git and check HTTPS access to the remote. Follow the next action in the error. |
| You want to stop the run. | Tell the agent in the chat. It relays your words, or shows the core's page. As a last route, run `adlc-next stop` in a terminal, on the run's branch, and type `stop`. |
| You stopped a run and want to continue it. | In an OpenCode chat, ask the agent to resume the run, and confirm on the core's page. Or run `adlc-next resume` in a terminal, on the run's branch, and type `resume`. The stopped step runs its checks again. |

## Read doctor's output

`adlc-next doctor` prints one line for each check. A missing prerequisite or pack tool still exits with zero, so read
every line. In a terminal, doctor groups the lines under headings and marks each one: `✅` passes, `⚠️` needs a fix,
`💡` is a note and `❌` means doctor stopped. This table explains each line by its name.

| Line | What it means | What to do |
|---|---|---|
| `doctor:` | Doctor stopped. | Follow the fix it prints. |
| `remote: missing:` | Origin refuses the run's evidence refs, so `adlc-next start` refuses here. Doctor prints it first. | See [the remote cannot hold a run](#the-remote-cannot-hold-a-run). |
| `publication:` | Where origin holds a run's evidence. `branch mirror` means `refs/heads/adlc/*`. | On `missing`, see [the remote cannot hold a run](#the-remote-cannot-hold-a-run). |
| `run-branch: warning:` | The current branch is under `adlc/`, and runs on this remote publish to the branch mirror there. `start` refuses on this branch. | See [a branch under adlc/](#a-branch-under-adlc). |
| `git-history: warning:` | The clone is shallow, so `start` can fail to find the run base. | See [a shallow clone](#a-shallow-clone). |
| `run-base: warning:` | The clone has a remote named `origin`, but no local ref of origin's default branch. `start` refuses here, because it cannot find the run base. | Run `git fetch origin`, then `git remote set-head origin --auto`. |
| `plugin:` | The folder of the OpenCode plugin. | On `installed` or `updated, restart OpenCode once`, restart OpenCode. On `not set up` or `disabled`, run `adlc-next setup opencode` if you use OpenCode. |
| `claude-code-adapter:` | Whether the Claude Code adapter files match this core. Doctor shows it only while Claude Code is set up. | On `updated`, start a new Claude Code session. |
| `claude-code-hooks:` | Whether the Claude Code hooks are in place and can run. | On `not installed`, `missing` or `not active`, follow the printed fix. Then start a new Claude Code session. |
| `harness:` | The harness whose shell runs doctor: `claude-code`, `opencode`, `openchamber` or `none detected`. | Nothing. |
| `claude-code-session:` | Whether the session-start hook recorded the Claude Code session that runs doctor. | On `missing`, start a new session after `adlc-next setup claude-code`. For a cloud session, see [cloud sessions](../adapters/claude-code/README.md#cloud-sessions). |
| `claude-code-mcp:` | Whether Claude Code loads the `adlc-next` MCP server, which gives the agent the `adlc_next` tool. | On `missing` or `unsure`, follow the printed steps. For a cloud session, see [the tool in a cloud session](../adapters/claude-code/README.md#the-adlc_next-tool-in-a-cloud-session). |
| `skill:`, `settings-skill:` | The installed skills. | Nothing. |
| `opencode: warning:` | OpenCode reads a different config folder. | Unset the variable it names, then run doctor again. |
| `opencode: note:` | OpenCode is set up, but `opencode` is not on `PATH`. | Install OpenCode, or ignore the line when you use only the OpenChamber app or the command line. |
| `binary:` | The binary that this shell finds. | Check that it is the version you expect. `adlc-next --version` also names the branch and commit of a branch build. Run `adlc-next update` to change it. |
| `plugin-binary:` | The binary path that the plugin is pinned to. | Nothing. |
| `plugin-binary: warning:` | A plugin binary record names another binary than the one doctor pins. The two binaries can refuse each other's runs with `table-mismatch`. | Follow the printed fix, then restart the harness. |
| `opencode-path:` | The desktop app's `PATH` would not find the binary, so doctor pinned its path. | Nothing. |
| `pack-tools …` | The tools for each language pack. | On `missing`, follow the printed fix. |
| `mutation-coverage …: warning:` | Mutation cannot find the coverage tools of a pack, so a mutant that the switched build cannot decide runs every test. Mutation can then take hours. | Follow the printed fix, such as `rustup component add llvm-tools`. Then run doctor again. |
| `curl:` | The curl version. | On a warning, install a newer curl. |
| `git:` | The git version. `missing` means git is older than 2.39 or did not answer. | Install git 2.39 or later. Then run doctor again. |
| `origin: warning:` | The clone has no remote named `origin`. A run cannot publish its evidence or open its pull request. | Run the commands that the line prints. |
| `repository: skipped:` | Doctor ran outside a git repository, so it skipped the repository checks. | Run doctor again from inside the repository. |
| `cargo-test-wrapper:` | The Cargo test wrapper that this shell sets. Doctor prints it only when `ADLC_NEXT_CARGO_TEST_WRAPPER` is set. | On a warning, set an absolute path to an executable file, or unset it. Then restart OpenCode. |
| `cargo-target: warning:` | `CARGO_TARGET_DIR` or `CARGO_BUILD_TARGET_DIR` is set. The Cargo checks of every run and your own builds then share one target folder. They wait for each other and rebuild each other's changes. | Unset the variable that the line names. Then restart OpenCode. |
| `git-signing:` | A git signing key is set. | See [signing](#signing-problems). |
| `git-signing: warning:` | `git config user.email` is not in `signing.emailDomain`, so the gate refuses your owner approvals. | Run the `git config user.email` command that the line prints. See [signing](#signing-problems). |
| `git-signing: note:` | `commit.gpgsign` is set. `adlc-next` asks for signatures itself. | Nothing. |
| `git-signing: missing:` | Git cannot sign: the key file does not exist, or the clone's own git config sets a signing program that the signer refuses. | Follow the printed fix. See [signing](#signing-problems). |
| `gh-auth:` | A GitHub token can read the current repository. The line names the cause when it cannot. | Follow the printed fix. |
| `gh-auth: warning:` | The token can read the repository, but GitHub says it cannot push. A run cannot push its branch or open its pull request. | Use a token with write access. See [GitHub access fails](#github-access-fails). |
| `completion:` | Tab completion for the shell that `SHELL` names. `installed` means doctor wrote or updated it. | On `missing`, follow the printed fix. Open a new shell after `installed`. |
| `run-documents:` | Run files under `.adlc/changes/` can be committed. | Follow the fix it prints. |
| `runs:` | Each open run that needs attention: a leftover mutant, an older approval schema, a check command group that a dead core left, or evidence from another core version. `runs: ok` means none. | Follow the `Fix:` text on the line. |
| `worktrees:` | The worktrees that `adlc-next` made for this repository, their size on disk, and the idle ones. `none made by adlc-next` means none. | Nothing. Doctor never removes a worktree. `adlc-next update` removes idle ones. To free disk space now, run `git worktree remove <path>` for an idle one. |
| `learn-ci:` | Whether the workflow that proposes learnings every week is in the repository. `absent` means it is not. | On `absent`, run `adlc-next init --learn-ci` if you want the workflow. On `warning`, remove the file and run `adlc-next init --learn-ci` again, or make the file readable. |
| `static-check …` | The command for each pack check, and where it comes from. | Check your repository settings if it is not what you expect. |
| `static-check-run …` | The result of each pack check command, run once. Doctor prints it only with `--run-static-checks`. `broken` means that the command failed but named no file and location, so `test-first` refuses it. | On `failed`, `broken` or `not run`, run the command that the line names and read its output. Follow the printed fix, then run `adlc-next doctor --run-static-checks` again. |
| `external-pack:` | Each external rule pack that the committed config at `HEAD` names, with its version and digest. `refused` means that the core cannot use the pack. A required pack that is refused makes runs refuse. | On `refused`, correct the pack at the path that the line names, and commit it. On `warning`, follow the printed text. |
| `base-tests:` | The result of the test command, run once on `HEAD`. Doctor prints it only with `--run-base-tests`. `failed` names the test targets that already fail before any change. `stopped` names the last test target that started, how many finished and whether a test failed before the stop. | On `failed`, fix those tests on the base branch in a separate pull request, or fix the machine. Read the log that the line names. Then run `adlc-next doctor --run-base-tests` again. On `stopped`, add `--scope <path>` to run only the test command that build selects for a change to that path. |
| `human-gates:`, `human-gate …` | The human gate table that the repository settings and the organisation policy give: the level, the maximum, and one line for each gate with its decider. The `human-gates paths`, `floorPaths`, `grantKeys`, `remoteApproval`, `promptApproval`, `proxyAnswers` and `chatApproval` lines show the other keys that are set. A `human-gates obsolete:` line names a key that changes nothing, such as `promptRefreeze`; remove it. Doctor prints the table only when `humanGates` is set. | Check the table if it is not what you expect. On `human-gates: missing:`, follow the printed fix. On `human-gates obsolete:`, remove the key that the line names. |
| `core:` | This `adlc-next` is older than the repository needs. Runs can refuse keys that it does not know. | Update the core: ask the agent, or run `adlc-next update --yes` with a release tag or a branch. |
| `standing-grant:` | The standing grant of this clone: its ID, its scope, its level and when it ends. Doctor prints it only when a standing grant exists. A `warning` means that the grant is not valid, has expired, is not valid yet, or lasts too long. Runs then ignore it. | On `warning`, sign a new grant on the core's page (`confirm` kind `grant` with `standing` true), or run `adlc-next grant --standing` in a terminal. If the grant is not valid yet, check the clock of this machine first. |
| `remote-key:` | Whether the SSH key that git signs with is in `humanGates.grantKeys` on the default branch. `adlc-next approve --remote` and the other `--remote` decisions sign with this key. Doctor prints it only when `gpg.format` is `ssh` and `user.signingkey` names a file. | A `note` needs no action unless you decide with `--remote`: local and chat approval do not read the list. On a `warning`, the base needs a listed owner key: add the public key there, or pass `--key` with a listed key. On `cannot read the public half`, pass `--key`. |
| `remote-approval:` | Only a signed remote approval can approve a plan here: the core's remote-decision page in an OpenCode chat on the owner's clone, or `adlc-next approve --remote`. This is so when `humanGates.remoteApproval` is `required`, or in a cloud session where the base closes chat approval and the question prompt cannot approve. `ok` names the number of keys in `humanGates.grantKeys`. | On `warning`, add the owner's SSH public key to `humanGates.grantKeys` in `.adlc/config.json` on the default branch. Or, when the owner accepts prompt approvals, set `humanGates.promptApproval` to `allowed` there. Or, when the owner accepts that the agent relays their chat approval, remove `chatApproval: off` there. |
| `proxy-answers:` | Whether the local default branch ref allows [proxy answers](glossary.md) (`humanGates.proxyAnswers`). In a non-eval run whose trusted base allows it, a proxy may answer an open planner question, not approve, stop, grant, waive or delegate. `off` means the base sets `off` or does not set the key. Doctor reads the local default branch ref, not the working tree. A run reads its trusted base. | On `config error`, follow the printed fix. If proxy answers are off, relay the question to the owner. Only the Claude Code `adlc_next` tool can send a proxy answer. To allow them in a dogfood repository, a maintainer sets `humanGates.proxyAnswers` to `allowed` on the base branch. See [proxy answers](contract.md#proxy-answers) for the limits. |
| `proxy-answers: cannot read the base (no default branch ref), so it counts as off` | Doctor cannot find one default branch ref, or cannot read the refs. It treats proxy answers as off. | Run `git fetch origin`, then `git remote set-head origin --auto`. If the refs still cannot be read, repair the refs or repository. Run doctor again. |
| `proxy-answers: cannot read <ref>, so it counts as off` | Doctor found the default branch ref, but cannot read it. It treats proxy answers as off. | Run `git fetch origin`. If the ref still cannot be read, repair the ref or repository. Run doctor again. |
| `chat-approval:` | Whether the local default branch ref allows a relayed chat approval (`humanGates.chatApproval`), as the core reads it. `allowed` means that the agent may relay the owner's approval from the chat. In a Claude Code cloud session with a native question prompt, `ok` says the same. `off` means that the base sets `chatApproval` to `off`, or that `humanGates.remoteApproval` or `humanGates.ownerCountersign` is `required` there. The line then names that setting. Doctor reads the local default branch ref, not the working tree. A run reads its trusted base. | On `config error`, follow the printed fix. Chat approval is on by default. To turn it on again, remove `chatApproval: off` from `humanGates` on the default branch. Required remote approval or owner countersignature still prevents chat approval; use the required approval route. To turn chat approval off, set `chatApproval` to `off`. |
| `chat-approval: cannot read the base (no default branch ref), so it counts as off` | Doctor cannot find one default branch ref, or cannot read the refs. It treats chat approval as off. | Run `git fetch origin`, then `git remote set-head origin --auto`. If the refs still cannot be read, repair the refs or repository. Run doctor again. |
| `chat-approval: cannot read <ref>, so it counts as off` | Doctor found the default branch ref, but cannot read it. It treats chat approval as off. | Run `git fetch origin`. If the ref still cannot be read, repair the ref or repository. Run doctor again. |
| `model …` | The model for each role. | Check the model if it is not what you expect. |
| `models:` | The `models` repository setting cannot be read, or a note on it. A note names a virtual family prefix that no role uses. | Follow the printed fix. See [model families](configuration.md#model-families). |
| `eval:` | The eval config, its key and `ssh-keygen` are usable. Doctor prints it only when `ADLC_NEXT_EVAL` is set. | On `missing`, follow the printed fix. |
| `signing: note:` | Another program could approve with your key without asking you. The line names the key that git signs with. | Optional: use a key that needs a touch. See [signing keys](signing-keys.md). |
| `OK` | The last line. The plugin and the skills are current, and `PATH` finds this binary. | Nothing. Read the other lines too. |

## The binary is not found

- Put the binary first on `PATH`. Check the `PATH` of the app that starts OpenCode, not only your shell.
- An app started from the Dock or a launcher may not see your shell profile. Set `ADLC_NEXT_BIN` to the absolute
  path of the binary in that app's environment.

## OpenCode does not load the plugin

- If OpenCode is not set up or you disabled it, run `adlc-next setup opencode` and restart OpenCode. Doctor does not
  install it while it is off.
- Doctor installs the plugin in one OpenCode config folder. A server that reads another folder does not see it.
- Unset `OPENCODE_CONFIG_DIR`, or point it at the folder that doctor names.
- Use an absolute `HOME` or `XDG_CONFIG_HOME`, without `..`. Then run `adlc-next doctor` again and restart OpenCode.

## Signing problems

The gate accepts a signature only when GitHub shows it as **Verified** with an email in the allowed domain.

- Set `user.signingkey` and `gpg.format` in git for your key.
- Add the public key to GitHub as a **signing key**. An SSH authentication key alone is not enough.
- In the repository, `git config user.email` must print an email that is verified on your GitHub account.
  A repository setting wins over the global one.
- A GitHub `noreply` email cannot match the allowed domain. Doctor warns when `user.email` is not in `signing.emailDomain`.
- Do not turn off signing to pass a check.

If your recent commits show **Verified** on GitHub with the right email, signing is set up.

## An unattended run needs the owner

An agent never approves for itself. Each owner decision needs the owner: their own words in the chat, their click on
the core's page, or their command in a terminal. See [owner decisions](contract.md#owner-decisions).

An unattended run reaches an owner gate in one of these ways:

- A person signs a [launch grant or a standing grant](contract.md#run-grants) before the run. The grant names the gates
  that runs may settle without a person. Set it up with `adlc-next grant`.
- With a grant, the [model approver](contract.md#the-model-approver) can approve a decision that the rules would take.
  It escalates every other decision to a person.
- A person answers the gate in the chat or on the core's page. The terminal, for example `adlc-next approve` at plan
  approval, is the last route.

A person must also be able to sign. Run `adlc-next doctor` in the same environment. A `git-signing: warning:` line
means `user.email` is not in `signing.emailDomain`, so the gate refuses the approval.

## The lead chat gets no prompt for a child run

- Check that the child session is linked to the lead chat. In OpenChamber, create it with
  `tools.openchamber({action: "session.create", parameters: {ownWork: true, worktree, startRef}})` instead of the
  harness's own session tool. Under Claude Code, set `ADLC_NEXT_LEADER_SESSION` to the lead session id. A start by
  an unlinked session shows a notice that its prompts stay in that chat.
- In the lead chat, call `status` with the child run id on a wake or a relayed `ask` block. Text in chat does not
  pass for the owner's answer and is never consent. Under Claude Code the core pushes no wake, so poll `status`.
- The core resends a wake every 60 seconds, at most twice more per wait, until the lead calls `status`. After three
  notices it logs `leader-notice-exhausted`. The lead can still call `status` with the child run id.
- A child without the `question` tool returns the `ask` block to its lead unchanged. The lead shows the prompt from
  its `status` reply.

## GitHub access fails

- Install `gh`, run `gh auth login`, and check that you can push to `origin`.
- A custom `XDG_CONFIG_HOME` can hide your `gh` login. Set `GH_CONFIG_DIR` to the folder that holds it.
- For GitHub Enterprise, set `GITHUB_API_URL`. The core does not pass `GH_ENTERPRISE_TOKEN` to `gh`. Set `GH_TOKEN`
  or `GITHUB_TOKEN` instead.
- The pull request gate reads only `GITHUB_TOKEN`.

## The remote cannot hold a run

A run publishes signed evidence to origin. Origin must accept pushes to `refs/adlc/*`, or to the
[branch mirror](contract.md#the-branch-mirror) `refs/heads/adlc/*`.

- A git proxy that allows only branches uses the branch mirror. `start` says so in its notice.
- A proxy that allows only one branch, such as an agent session branch, can hold neither. Run the agent where origin
  accepts one of the two namespaces.
- With the branch mirror, keep `adlc/**` out of workflows that run on every push: add `branches-ignore: ['adlc/**']`.
- Protect `adlc/cert/**`, `adlc/evidence/**` and `adlc/reviewed/**` with a ruleset that blocks deletion and force
  push. Leave `adlc/probe/**` out. Then nobody can rewind or remove a run's published mirror. See
  [protection](contract.md#95-protection) for the limits.
- When `publication.branchMirror` is `false` in `.adlc/config.json`, remove it to allow the mirror.

## A branch under adlc/

Do not use a branch named `adlc` or a branch under `adlc/`. The branch mirror `refs/heads/adlc/*` holds run evidence
there. When origin needs the mirror, `start` refuses with `publication-refused` on such a branch.

- Rename the branch, for example `git branch -m adlc/fix fix/name`. Then call `start` again.
- If a tool names the branch for you, such as a cloud agent session, ask it for a name outside `adlc/`.

## A shallow clone

A shallow clone has only part of the history. `start` then can fail to find the run base, the commit where the run
branch leaves origin's default branch. `start` never fetches the history by itself.

- Run `git fetch --unshallow origin`. Then call `start` again.
- In CI, check out the full history, for example with `fetch-depth: 0`.

## Report a problem

In OpenCode, type `/adlc-next bug-report`, or ask the agent to report a problem.
The skill asks what happened, shows you the full issue and files it only when you agree. It links related issues.

You can also open an issue yourself. Run `adlc-next report` on the run's branch and paste its output.
It lists the run id, the step, the refusal and the versions, with secrets removed.

The output leaves out the branch name, the run title and the request text, because these can name private work.
In the refusal text, it shows `<private>` for the branch, the run folder, the repository folder and your home
folder. Do not paste secrets, private code or private names in a public issue.
