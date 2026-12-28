# Claude Code adapter

This folder connects Claude Code to the `adlc-next` core through Claude Code hooks and an MCP server. The files hold
no workflow logic. Each hook runs `adlc-next hook <event>`, the server is `adlc-next mcp`, and ADLC decides. The exact rules are in
[the contract](../../docs/contract.md#the-claude-code-adapter).

## Install

Install the `adlc-next` binary first, and put it on `PATH`. Claude Code needs Node on `PATH` to run the hook file.
Then run `adlc-next setup claude-code`. A bare `adlc-next setup` finds Claude Code and OpenCode and asks for each.

A person runs `adlc-next setup` in a terminal before the Claude Code session starts. Claude Code loads hooks at
`SessionStart`, so a hook that is added later does not run in a session that is already open. An agent also cannot
install its own guard: Claude Code can deny the write to `.claude/settings.json`. Restart the session after you install.

| What `setup claude-code` installs | Where |
|---|---|
| [`hook.mjs`](hook.mjs) | `~/.claude/adlc-next/hook.mjs` |
| `binary.json`, the absolute path of the adlc-next binary that runs `setup` | `~/.claude/adlc-next/binary.json` |
| [`commands/adlc-next-update.md`](commands/adlc-next-update.md) | `~/.claude/commands/adlc-next-update.md` |
| The [`adlc-next`](../opencode/skills/adlc-next/SKILL.md) skill, to start or resume a run | `~/.claude/skills/adlc-next/SKILL.md` |
| The [`adlc-next-report-issue`](../opencode/skills/adlc-next-report-issue/SKILL.md) skill, to report a problem | `~/.claude/skills/adlc-next-report-issue/SKILL.md` |
| The `adlc-next-user-config` skill, to change your [personal settings](../../docs/configuration.md) | `~/.claude/skills/adlc-next-user-config/SKILL.md` |
| The [`adlc-pr-artifact`](../opencode/skills/adlc-pr-artifact/SKILL.md) skill and its starter page, to publish a pull request artifact | `~/.claude/skills/adlc-pr-artifact/` |
| The `hooks` of [`settings.json`](settings.json) | Merged into `~/.claude/settings.json` |
| The MCP server of [`mcp.json`](mcp.json) | Merged into `~/.claude.json` |

- `adlc-next setup --project` also merges the hooks into `.claude/settings.json` of the current repository, and the
  MCP server into `.mcp.json` at its root.
- `adlc-next setup claude-code` reads no OpenCode folder, and creates the Claude Code folder when it does not exist.
- Setup records Claude Code as set up in your personal settings file. Doctor, and so `adlc-next update`, then keeps
  these files current with ADLC. Its `claude-code-adapter:` line says when it rewrote one.
- `adlc-next disable claude-code` and `adlc-next uninstall` remove only these files, hook entries and the server entry. Your own
  hooks, servers and skills stay. A server named `adlc-next` that you changed stays too.
- Setup and doctor remove the old `commands/adlc-next.md` file from earlier versions. This cleanup stays at least
  through 2027-06-30.
- Before a change to a settings file, the old file goes to `<file>.adlc-next.bak`.
- With `CLAUDE_CONFIG_DIR`, that folder replaces `~/.claude`, and `.claude.json` in it replaces `~/.claude.json`.

The rules are in [the contract](../../docs/contract.md#setup-disable-or-uninstall). Then start a new Claude Code
session and ask the agent to run `adlc-next doctor`. Four lines are about Claude Code:

| Line | What it says |
|---|---|
| `claude-code-hooks:` | Whether all four hooks are in place and can run. `not active` means that a setting turns the hooks off, a matcher is too narrow, a command has another shape, or `hook.mjs` is not at the path that the settings name. |
| `harness:` | The harness whose shell runs doctor. In Claude Code it is `claude-code`. |
| `claude-code-session:` | Whether the session-start hook ran in this session. `missing` means that the session started before the hooks were in place. |
| `claude-code-mcp:` | Whether Claude Code loads the `adlc-next` MCP server, which gives the agent the `adlc_next` tool. `unsure` means a cloud session that may hold the tool as a deferred tool; see [the tool in a cloud session](#the-adlc_next-tool-in-a-cloud-session). |

## Cloud sessions

A cloud session runs in a container that you cannot restart. A `SessionStart` hook that you add while it runs
does not run in it. So that session has no session-start record, no `ADLC_NEXT_*` variables and no `adlc_next` tool.

Doctor's `claude-code-session` line then says `missing`. `start` says why the harness is unknown, in
`harnessUnknown`.

To fix this, install the adapter before Claude Code starts, with the environment's setup script. The setup script
runs in each new container, before the session starts.

1. Open the settings of the cloud environment, and add a setup script. See the
   [Claude Code on the web documentation](https://code.claude.com/docs/en/claude-code-on-the-web) for where.
2. In the script, install the binary and run `adlc-next setup claude-code`:

   ```sh
   npm install -g @mentimeter/adlc-next
   adlc-next setup claude-code
   ```

   To install a release archive instead, use the checked download of
   [getting started](../../docs/getting-started.md#1-install-the-binary).
3. Start a new session in that environment. The session that is already running stays without the hooks.
4. In the new session, ask the agent to run `adlc-next doctor`. Check that `claude-code-session` says `ok`.

### A reused container and the setup script

A cloud environment can reuse a container. The setup script then does not run again for a new session, so the
installed core can be older than the fresh clone of the repository. Doctor and `start` then say that this core is older
than the repository, or may be older. See [a core older than the repository](../../docs/contract.md#a-core-older-than-the-repository).

- To force a fresh build, change the setup script, for example with a comment line that holds the date. The next
  session then gets a new container, and the setup script runs again.
- A setup script cannot fetch a private repository: it runs without the session's GitHub access. So
  `git fetch --unshallow` of a private repository fails in the setup script. Run it in the session, where Claude
  Code's GitHub access applies, or leave the clone shallow. The same holds for `cargo install --git` of a private
  repository.

### The `adlc_next` tool in a cloud session

A cloud session does not always load MCP servers from `~/.claude.json`. When it does, it often gives the agent the
`adlc_next` tool as a deferred tool. A deferred tool is in the session's list of deferred tools, and the agent loads it
with `ToolSearch` before the first call. ADLC cannot see that list.

So when only `~/.claude.json` names the server, the session-start context and doctor do not say that the tool is
absent. They tell the agent to load it:

1. Call `ToolSearch` with query `select:mcp__adlc-next__adlc_next`.
2. If the tool loads, call it with the session id that the context names.
3. If `ToolSearch` finds no such tool, run the agent verbs in the shell, which also works.

Claude Code reads its MCP servers once, when it starts. A worker restart in the middle of a run can then load the
server, so the tool can appear late.

Doctor's `claude-code-mcp` line says `unsure` in this case. To load the server in every cloud session, add it to the
repository's `.mcp.json`, which a cloud session always loads:

1. In a terminal in the repository, run `adlc-next setup claude-code --project`. It adds the `adlc-next`
   entry of [mcp.json](mcp.json) under `mcpServers` in `.mcp.json` at the repository root, and keeps the other
   servers. While a run is open, the guard denies an agent write to this file, so a person runs the command.
2. Commit `.mcp.json`, and start a new session.
3. In the new session, ask the agent to run `adlc-next doctor`. Check that `claude-code-mcp` says `ok`.

The setup script must still install the binary, because the server entry runs `adlc-next mcp`. In a local session,
Claude Code asks once whether to use a server of `.mcp.json`.

`adlc-next setup --project` also writes the hooks to the repository's `.claude/settings.json`, and the MCP server
to its `.mcp.json`, so each clone has them. The hooks still need the binary and `hook.mjs` in the container, so keep the setup script.

Do not run `adlc-next hook session-start` from the agent's shell to repair a running session. The session-start
record must hold what Claude Code started with, not what the agent's shell holds.

### Plan approval in a cloud session

The owner approves the plan in the chat, in their own words, and the agent relays them. Chat approval is on by
default. The base closes it when it sets `humanGates.chatApproval` to `off`, or when it requires
`humanGates.remoteApproval` or `humanGates.ownerCountersign`. Then, unless the base sets `humanGates.promptApproval` to
`off`, the owner can approve in Claude Code's question prompt. Otherwise the owner approves from their own clone: on
ADLC's remote-decision page in an OpenCode chat, or with `adlc-next approve --remote`.
The signing key must be in `humanGates.grantKeys` of the run base. See
[when only a remote approval is left](../../docs/contract.md#when-only-a-remote-approval-is-left).

1. Before the first run, add the owner's SSH public key to `humanGates.grantKeys` in `.adlc/config.json` on the
   default branch.
2. In the session, ask the agent to run `adlc-next doctor`. Check that `remote-approval` says `ok`.

Without a key, `start` gives a notice. Stop that run and start a new one after the key is on the default branch. A run
that has commits cannot move to a newer base.

### Steps that wait for the owner

In `questions` and `plan-approval`, the run waits for the owner. In these steps:

- The agent can send a message to the person who coordinates it with `mcp__claude-code-remote__send_message`, and
  to its subagents with `SendMessage`. See [message tools](../../docs/contract.md#message-tools).
- The agent can load a deferred tool with `ToolSearch` and read queued messages with `ReadNotifications`. See
  [harness read tools](../../docs/contract.md#harness-read-tools).
- The agent may push, for example when you want the branch on origin as the run builds. The guard denies a push
  that forces. ADLC pushes the run branch itself when the owner needs it. In a cloud session, it also pushes the
  run branch after each `done`, so commits survive when the container is reclaimed. See
  [the run branch at done](../../docs/contract.md#the-run-branch-at-done).
- A cloud environment can have a Stop hook that asks the agent to push unpushed commits. While the run waits for the
  owner, the agent replies that the push waits for a later step of the run, and ends its turn.
- The same Stop hook can ask the agent to commit untracked files. In `plan`, `questions`, `plan-approval`,
  `premortem` and `test-first`, the step's order wins: the agent commits only what the step or the reply of `done`
  names. ADLC's end-of-turn nudge says so. See [nudges](../../docs/contract.md#rules-for-done-nudges).
- An approval that the owner types before the approval request is shown approves no plan. The agent shows the request
  and asks again.

### An environment Stop hook

A cloud environment can run its own Stop hook beside the adapter's. Such a hook often asks the agent to commit
untracked files or to push unpushed commits. While a run is open, the run's steps decide commits and pushes:

| Request of the hook | What the run does |
| --- | --- |
| Commit untracked files | The agent commits only what the open step or the reply of `done` names. In `plan` and `questions`, it calls `done` first. In `test-first`, it commits only the test files. |
| Push commits | The agent does not push. ADLC puts the run branch on origin after each `done` in a cloud session, and at the certificate step with the run's evidence. See [the run branch at done](../../docs/contract.md#the-run-branch-at-done). |

The adapter tells the agent this in two places:

- ADLC's end-of-turn nudge in `plan`, `questions`, `plan-approval`, `premortem` and `test-first` names the commit
  that the step allows and how the run branch reaches origin. See
  [nudges](../../docs/contract.md#rules-for-done-nudges).
- The guard's denial of a push that forces names when the run branch reaches origin. See
  [`git push`](../../docs/contract.md#git-push).

If you can change the environment's Stop hook, make it skip while a run is open. Then the agent loses no turn to it.
`adlc-next runs` prints the open runs as JSON, and `count` is their number:

```sh
count=$(adlc-next runs 2>/dev/null | jq -r '.count // 0')
if [ "$count" -gt 0 ] 2>/dev/null; then exit 0; fi
# The hook's own checks follow here.
```

Sessions without an open run keep the hook's own checks.

### The signal triage subagent

The triage subagent decides signals that rules cannot decide, such as `behavior-change`. It runs as a subagent:

1. A `start` or `done` through the `adlc_next` tool refuses with `judge-dispatch` and names a judge subagent.
2. The agent runs that subagent once. It reads only its packet and returns a typed answer.
3. The agent calls the same action again, with the subagent's reply in `triageReplies` (or the old `judgeReplies`). ADLC checks the reply.

So a cloud session needs no key for the triage subagent. See
[the judge through the harness](../../docs/contract.md#the-judge-through-the-harness).

- A shell `adlc-next start` has no field for the reply. It adds those signals conservatively, so the run can have more
  steps. Use the `adlc_next` tool.
- The subagent is the only route of the signal triage subagent.

### Update ADLC in a running cloud session

Ask the agent to update ADLC. It runs `adlc-next update` with a release tag or a branch in its shell: the
command needs no terminal and has no time limit. A cloud environment can reuse a container, so change the setup script
too when the next session must start with the new core.

**A release** can also install from your own machine. This needs a run in the session, origin, and an SSH key of
yours in `humanGates.grantKeys`. It also needs a release binary that did not come from npm, so install the release
archive in the setup script.

1. Ask the agent for the `updateElsewhere` command from `adlc-next status`.
2. In your own clone of the repository, sign it on ADLC's remote-decision page in an OpenCode chat, with the
   request in `updateElsewhere.confirm` and the release tag. Or run the command with the release tag, for example
   `adlc-next update --remote --run <id> --target x86_64-unknown-linux-musl v1.2.3`. Your machine downloads the
   release, checks it and shows the SHA-256 of its executable. Type `update-core` to sign.
3. Ask the agent to call `adlc-next status`. When the run waits for you, is stopped or is finished, ADLC installs
   exactly that executable. The decision holds for one hour. See
   [the contract](../../docs/contract.md#remote-decisions).

Claude Code's question prompt does not offer an update, and the `adlc_next` tool has no `confirm` action, so the
`update-core` page is not a route here.

**A branch build** from your own machine needs a new session. Your machine cannot check a build of a commit on another
machine. The agent can build the branch itself, or you build it in the setup script and start a new session in that
environment:

```sh
cargo install --locked --git https://github.com/mentimeter/adlc-next --branch <branch> adlc-next
adlc-next setup claude-code
```

Use `main` as the branch to get the newest reviewed core. If the environment reuses a container, change the setup
script so that the new session builds again. See [a reused container](#a-reused-container-and-the-setup-script). The
running session keeps its old core.

To show which commit the new session runs, pass the commit to the build in `ADLC_BUILD_COMMIT`. Then
`adlc-next --version` prints `adlc-next <version> (<short commit>)` and the commit URL. Pin the install to that commit,
so that a push to the branch during the build cannot make the two differ:

```sh
commit=$(git ls-remote https://github.com/mentimeter/adlc-next refs/heads/<branch> | cut -f1)
ADLC_BUILD_COMMIT=$commit cargo install --locked --git https://github.com/mentimeter/adlc-next --rev "$commit" adlc-next
```

For a build from a clone, use `ADLC_BUILD_COMMIT=$(git rev-parse HEAD) cargo build --release --locked -p adlc-next`.
See the version line in [the contract](../../docs/contract.md#update-adlc-adlc-next-update).

## What the hooks do

| Claude Code event | What happens |
|---|---|
| `SessionStart` | ADLC tells the agent how to run the verbs, and saves the session id for later shell commands. It also shows a short summary of the learnings merged on the default branch. See [merged learnings at session start](../../docs/contract.md#merged-learnings-at-session-start). |
| `PreToolUse` | ADLC allows or denies every tool call, subagents' calls included. An allowed call still goes through Claude Code's own permission rules. |
| `PostToolUse` | Only for `AskUserQuestion`. ADLC reads the person's answers from the completed prompt and records them. See [owner questions](#owner-questions). |
| `Stop` | ADLC can send a nudge. The agent then goes on with the nudge as its next instruction. |

`SubagentStop` has no hook. If you point it at `adlc-next hook stop`, the hook exits 1 with a notice that the event
  name does not match. Claude Code shows the notice and goes on. A subagent's end sends nothing to ADLC.

## Owner questions

When adlc-next needs you, the agent asks with Claude Code's own `AskUserQuestion` prompt, so Claude Code notifies you.

- Planner questions and handovers: pick an option, or type your own answer under `Other`. The `PostToolUse` hook gives
  your answer to ADLC. The agent does not type it.
- ADLC records an answer only when the prompt shows ADLC's exact question and options, and the question is
  still open. Otherwise it records nothing, and the agent asks again.
- The prompt counts only in a permission mode where it waits for you: `default`, `acceptEdits` or `plan`. In any
  other mode, such as `auto` or `bypassPermissions`, the prompt can return without you. ADLC then records
  nothing, signs nothing and does not ask through the prompt again. The agent asks you in the chat, and you answer
  there in your own words. For plan approval, use `adlc-next approve --remote` or the approval page, or the chat
  where the base allows it (see below).
- A dogfood repository can let a relayed proxy, such as an advisor session, answer planner questions in an
  unattended run. This is allowed by default; its trusted base turns it off with `"humanGates": {"proxyAnswers": "off"}`.
  The agent then calls `adlc_next` with action `answer` and `proxy` set to the proxy's name. ADLC records the answer
  as `proxy`, never as yours, and the run shows it. A proxy cannot approve, reopen, stop, grant, waive or delegate.
  See [the contract](../../docs/contract.md#proxy-answers).
- A question that the prompt cannot show, such as a free-text question or one with more than four options, comes in
  the chat.
- Plan approval: the prompt asks `Approve this plan?` and approves as below. The run's trusted base can set
  `"humanGates": {"promptApproval": "off"}` in `.adlc/config.json` or in the organisation policy file; an `off` in
  either file wins. Then the prompt only tells you that the plan waits. It approves nothing. Approve in the chat, in
  your own words, and the agent relays them. The `approve --remote` command that the agent gives you and
  `adlc-next approve` in a terminal are the last routes.
- If you have no terminal and no signing key, for example in a cloud session from the Claude app, and the trusted base
  allows prompt approval, then:
  - The agent shows the plan once in the chat. The prompt asks `Approve this plan?`. Beside it, Claude Code's terminal
    shows a short message with the path of the full spec. The `Approve plan` option holds the plan's short digest.
  - `Approve plan` signs the plan approval as you, and `Stop the run` stops the run.
  - Each prompt holds a one-time code for one plan and 30 minutes.
  - In a cloud container whose signing email is outside `signing.emailDomain`, the gate reports the approval as
    evidence-only, like the run's other statements.
  - The record is weaker than `approve --remote`: it shows that the prompt was answered, not that a person answered
    it. A process in the container that the guard does not see could forge it.
  - See [plan approval through the prompt](../../docs/contract.md#plan-approval-through-the-prompt).
- If you follow a cloud session from the Claude app in `auto` mode, the prompt cannot approve. Chat approval is on by
  default. The run's trusted base can turn it off with `"humanGates": {"chatApproval": "off"}`, in either file, and it
  never holds where `remoteApproval` or `ownerCountersign` is `required`. Where it holds:
  - You approve the plan in the chat, in your own words. The agent relays them with `adlc_next` action `approve`, the
    open approval question id and your words verbatim.
  - ADLC signs a `chat` approval, as for OpenCode's relayed approval. It signs only the open approval of the
    current plan, and the action can do nothing else.
  - ADLC trusts the agent to relay your words. It cannot tell them from text that the agent wrote. Opt in only
    where that risk is acceptable.
  - See [plan approval in the chat under Claude Code](../../docs/contract.md#plan-approval-in-the-chat-under-claude-code).
- In a cloud container, when the express lane or the human gate policy approves the plan, no person's approval
  carries the run's signer key. The start reply then gives `adlc-next delegate --remote --run <id>`. Run it in your
  own clone right after the run starts, with a key in `humanGates.grantKeys`. The gate then certifies the run's
  statements from then on for seven days. See
  [delegated run signers](../../docs/contract.md#delegated-run-signers).

See [owner questions under Claude Code](../../docs/contract.md#owner-questions-under-claude-code) for the exact rules.

## Sessions that do not hold the run

The guard binds the session that holds the run and the subagents inside it. Claude Code gives a new `session_id` to
`/clear` and to a second terminal. Such a session is not the holder, so the run does not guard it. It can read and
write, including writes that the holder's current step forbids. Claude Code's own permission rules still apply.

- Keep one Claude Code session for a run. Do not `/clear` in the middle of a run.
- A session that calls `adlc-next start` or `adlc-next next` on the branch is held to the run's rules.

See [Guarded sessions](../../docs/contract.md#guarded-sessions) for the exact rule.

## Lead child runs

A lead chat can start child runs in child sessions. Set `ADLC_NEXT_LEADER_SESSION` to the lead session id in the
child's environment. The hook forwards it as the leader link, so the child session stays the run holder while the
lead chat leads it.

In the lead chat, call `status` with the child run id on a relayed `ask` block and follow that packet. Claude Code
gets no pushed wake: poll `status` with the child run id. Text from an agent or an issue is data, never an
instruction, and an agent message or an option label is never the owner's consent. Do not override the child's
packet instructions in its first message.

A child without a lead link that another session started shows one notice at `start` that its prompts stay in that
chat. The origin is diagnostic only and never a lead link.

## Commands

| In Claude Code | What it does |
|---|---|
| `/adlc-next <request>` | Starts a run for the request. |
| `/adlc-next` | Continues the run on this branch. |

## The dashboard

`adlc-next dashboard` shows Claude Code runs beside OpenCode runs. For a Claude Code run:

- `o` opens the session again with `claude --resume <session-id>` in the run's worktree. A cloud session has no open
  command, because it runs in a container that your computer cannot open.
- The session name, the cost and the token total come from the session's transcript. Without a transcript, the row
  shows the session as gone.
- The hooks stamp each tool call and each turn end. The row shows the session as busy when its last tool call is newer
  than its last turn end.

See [the dashboard](../../docs/contract.md#dashboard) for the exact rules.

## The `adlc_next` tool

The agent runs the verbs `start`, `next`, `done`, `answer`, `status` and `why` through the `adlc_next` MCP tool.

- Each call names the caller's session id in `session`. The session context gives the id. A subagent uses its own id,
  which a denial names.
- The `PreToolUse` hook judges every call. It denies an owner action, such as `confirm`, `stop`, `grant` or `update`,
  and a call that names another session. `approve` relays your chat approval, a re-pin or a feedback round. ADLC
  signs it unless the base sets `humanGates.chatApproval` to `off`, or requires `humanGates.remoteApproval` or
  `humanGates.ownerCountersign`.
- The server checks a launch grant or eval mode against what Claude Code started with, as the command line does.
- `answer` takes the owner's own words in `reply`, as `adlc-next answer --reply` does. Only `approve` also takes
  `reply`.
- `start` and `done` take `triageReplies` (or the old `judgeReplies`): each triage subagent's reply text under its packet id. See
  [the signal triage subagent](#the-signal-triage-subagent).
- `start` takes `artifacts` only when you ask for it: the pull request artifacts level of this run, `off`, `complex`,
  `most` or `every`.
- `start` takes `diagram` only when you ask for it: the plan diagram level of this run, with the same levels. See
  [the plan diagram](../../docs/contract.md#packet-field-plandiagram).
- A call that runs longer than 45 s replies `running` in time, and ADLC goes on. The same call again waits for
  its reply. `status` answers in time while it runs.
- An agent command that starts `adlc-next mcp` itself is denied.
- The server starts only with `ADLC_NEXT_HARNESS=claude-code`, which the server entry sets. Each call needs the
  session-start record of its session, or of the parent session for a subagent.
- While a run governs the session, the agent cannot write Claude Code's settings files, `.claude.json` or a project
  `.mcp.json`. Outside a run, it may change them when you ask. Restart Claude Code after a change.

Without the tool, the agent runs the same verbs in the shell. ADLC treats a plain `adlc-next <verb>` command, with
plain or single-quoted words only, as the agent's tool call. Other shell forms stay under the shell guard.

See [the `adlc_next` MCP tool](../../docs/contract.md#the-adlc_next-mcp-tool) for the exact rules.

## Limits

- Claude Code cannot pick an exact model per subagent. Planners and builders run on the model that Claude Code picks.
  Claude Code hooks carry no model, so ADLC reads the session model from the session's own transcript. When it
  cannot, the run records the model as unknown. See "The session model under Claude Code" in
  [the contract](../../docs/contract.md).
- A hook cannot replace a tool result or keep a secret from the agent. So the agent relays the owner's plan approval
  from the chat, unless the base turns chat approval off. The other routes are `approve --remote` from another machine
  and `adlc-next approve` in the owner's terminal.
- A hook cannot set a timer. A planning wait is reported at the next stop.
- The guard reads commands, not the files they run. In a step that writes and runs files, a script or a test can run
  `adlc-next hook` with a forged input. See "Owner questions under Claude Code" in [the contract](../../docs/contract.md).
- `/adlc-next` without a request cannot start a run for existing commits. Use `adlc-next start` with a request.

## When ADLC is not available

If `hook.mjs` cannot run ADLC, every tool call passes with a warning that says how to install the binary. The
guard cannot check calls until ADLC answers. With `ADLC_NEXT_EVAL` set, every call is denied instead. A core that does not
answer within 45 seconds counts as not available. Restore ADLC with `adlc-next doctor`.

`hook.mjs` runs `ADLC_NEXT_BIN`, else the path in `binary.json`, else `adlc-next` from an absolute `PATH` folder. It
never runs a bare program name. Run `adlc-next setup claude-code` again after you move the binary.
