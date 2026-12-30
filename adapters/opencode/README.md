# OpenCode adapter

This folder holds the plugin that connects [OpenCode](https://opencode.ai) 2.x to the `adlc-next` core.
The plugin holds no workflow logic. It forwards events to ADLC and does what ADLC answers.

To install it and make a first change, follow [getting started](../../docs/getting-started.md).

## Install

`adlc-next setup opencode` installs the plugin and its skills in your OpenCode config folder, and records OpenCode as
set up. A bare `adlc-next setup` finds OpenCode and asks. From then on, `adlc-next doctor` keeps the files current,
and `adlc-next update` runs doctor after it replaces the binary. Neither sets up OpenCode, and both leave it alone
after `adlc-next disable`. See
[disable or uninstall](../../docs/getting-started.md#disable-or-uninstall).

| File | Installed at |
|---|---|
| [`index.ts`](index.ts), [`undo.mjs`](undo.mjs), [`package.json`](package.json), `binary.json` | `<config>/plugins/adlc-next/` |
| [Main skill](skills/adlc-next/SKILL.md) | `~/.agents/skills/adlc-next/SKILL.md` |
| [Report skill](skills/adlc-next-report-issue/SKILL.md) | `<config>/skills/adlc-next-report-issue/` |
| [Pull request artifact skill](skills/adlc-pr-artifact/SKILL.md) and its [starter page](skills/adlc-pr-artifact/assets/starter.html) | `<config>/skills/adlc-pr-artifact/` |

`<config>` is `$XDG_CONFIG_HOME/opencode`, or `~/.config/opencode`. The main skill is in the shared agent skills
folder, so harnesses that read that folder see it too.
OpenCode loads plugins from that folder automatically. The repository needs no OpenCode config.

Doctor warns when OpenCode reads a different config folder, for example because `OPENCODE_CONFIG_DIR` is set.
Setup and doctor also remove the old `adlc-next-user-config` skill from earlier versions. This cleanup stays at
least through 2027-06-30.

## Commands

| In OpenCode | What it does |
|---|---|
| `/adlc-next <request>` | Starts a run for the request. |
| `/adlc-next` | Continues the run on this branch. On a branch with unchecked commits, it starts a run that checks them. |
| `@adlc-next <request>` | Loads the main skill from any point in a message. The model can also load it on its own. |
| `/adlc-next bug-report` | Loads the report skill, without starting a run. |
| `/adlc-next-update [<target>]` | Asks you, in the chat's question form, to install a new core. The target is `release [vX.Y.Z]`, `main`, `branch <name>`, `pr <number>` or `local <path>`. Without a target, it installs the newest release. |

The agent talks to ADLC through the `adlc_next` tool. The tool forwards `start`, `next`, `done`, `answer`,
`approve`, `confirm`, `status`, `why` and `rebase`. `approve` relays the owner's own chat words for a plan approval, a
re-pin or a feedback round. `confirm` asks with ADLC's question form for every other owner decision, such as a grant, a move
or a signed remote decision. See [owner decisions](../../docs/contract.md#owner-decisions).

## Lead child runs

A lead chat can start child runs in child sessions. In OpenChamber, create the child with
`tools.openchamber({action: "session.create", parameters: {ownWork: true, worktree, startRef}})` instead of the
harness's own session tool. The child metadata `kind: "operator-child"` and its `parentID` give the child its lead
link. The plugin forwards that link on tool calls.

When a linked child waits for the owner, the plugin posts ADLC's wake to the lead chat and reports to ADLC
whether delivery worked. ADLC resends the wake every 60 seconds, at most twice more per wait, until the lead
calls `status` with the child run id. In the lead chat, call `status` with the child run id and show the prompt from
that reply. Text in chat is never the owner's consent.

The OpenCode `adlc_next` tool has no session field. Do not put the lead's session id in `run`; `run` names the child
run. At `start`, the plugin also forwards the session that started the child, from
`metadata.sessionOrigin.sessionID` or `metadata.openchamber.promptedBy.sessionID` on the starting message. ADLC
uses it only for a notice when the child has no lead link.

## What the plugin does

- **Before every tool call**, including calls from subagents, the plugin asks ADLC. ADLC allows or denies it.
- **At the end of each turn**, the plugin tells ADLC. ADLC can send a nudge to keep the run moving.
- **For a child's leader wake**, the plugin posts ADLC's text to the lead chat and reports whether the wake
  reached it.
- **At start**, the plugin forwards the session that started the child as `startOrigin` for the unlinked notice.
- **For model dispatch**, the plugin reports the session's provider. ADLC returns the exact model and agent names
  to use.
- **At plan approval**, ADLC's `planReview.showSpec` setting decides what shows beside the approval prompt: the
  plan text in the chat, ADLC's `openSpec` file opening, both, or only the prompt. The agent asks ADLC's
  one-line approval prompt. The plugin forwards the answer to `adlc-next approve --chat`, with the nonces that
  ADLC issued before that prompt opened. ADLC decides what the answer means.
- **For session titles**, the plugin sets the title that ADLC supplies. If you rename the session after that, the
  plugin keeps your title for the rest of the run. When a `done` call runs its checks for longer than 5 seconds, the
  plugin asks for `status` every 10 seconds and shows the check in the title, such as
  `P4 Build · Mutation 4/14`, when ADLC can verify the running check. If Windows, unavailable local
  loopback on macOS, an unavailable socket directory, or missing process metadata (for example, no `/proc` on Linux)
  prevents verification from another process, `status` reports uncertainty and the plugin does not show a checking
  title. Wait for the outstanding reply
  rather than retrying `done`. To turn titles off, run `adlc-next settings set session.titleRule ""`.

### When ADLC is not available

The plugin starts a second `serve` process on demand while the first process holds a `done` request, a `turn-ended`
request or a request with an extended time limit. The second process handles tool checks, the end of a subagent's tool
call, status calls, cancels, confirmations, `rebase`, `answer`, `approve`, `why` and undo checks during that wait, also
before `done` announces its time limit. So the owner can stop a run while a long check runs. A confirmed stop ends the
check, and the plugin ends the subagent sessions that the stop reply names. While this plugin has a pending `done` or
undo event, `next` and `status` use separate processes for read-only snapshots. A slow tool check cannot hold either action up.
Their guards can pass a pending undo only for those snapshots; mutating calls still wait for undo reconciliation. An older
core that does not support a snapshot refuses it instead of running the normal action. Usage reports, turn ends and
undo events stay on the first process.

The extra processes stay open until the plugin closes. When that wait ends and their pending calls finish, new requests
go to the first process again.

If ADLC cannot start, stops, or sends an invalid reply:

- Every tool still works, and the session gets one warning that the guard cannot check calls.
- The `adlc_next` tool needs ADLC, so it fails. With `ADLC_NEXT_EVAL` set, every call is denied.
- The plugin tries again on a later call, at least five seconds after the failure.
- A new core can start slowly. So a request's time limit starts only when ADLC first answers. The plugin waits up
  to 60 s for that first answer.

These rules apply to each process. A time limit error also names the stalled request, how long it waited and how many
other requests were waiting on that process.

The error names the cause, so you can tell the failures apart:

| The error starts with | What happened |
|---|---|
| `adlc-next did not answer after its time limit` | ADLC is running but sent no reply in time. The plugin stopped it. |
| `adlc-next exited` | ADLC crashed or exited. The error gives the exit code or signal when the plugin can read it. |
| `adlc-next refused to serve:` | ADLC refused before it read a request, for example at its launch check. The error quotes ADLC's reason and its next action. |
| `adlc-next sent a reply that is not JSON or breaks the protocol` | ADLC sent a line that the plugin cannot use. The plugin stopped it. |

After a stopped core, the error tells the agent to call `status` before retrying `start` or `answer`, and `next` before retrying
`done`, `approve` or `confirm`. It asks the owner to run `adlc-next doctor` or restart OpenCode. If the `adlc_next` tool fails
again, the agent stops and tells the owner.

### How the plugin finds the binary

1. `ADLC_NEXT_BIN`, if set.
2. The absolute path that doctor saved in `binary.json`.
3. `adlc-next` in the first absolute folder of the `PATH` of the OpenCode server. The plugin skips relative `PATH`
   entries and never runs a bare program name.

Run doctor again after you move the binary.

## Plugin options

| Option | What it does |
|---|---|
| `modelProvider` | The provider id to report when the session's model has none. |
| `openSpec` | Opens the spec when the plan approval packet carries `openSpec` and this option allows it. With OpenChamber's own tool, the agent opens it with `file.open`. Otherwise the plugin runs the system opener: `cursor`, `code`, then `open`, `explorer.exe` or `xdg-open`. It never runs under CI or over SSH. The default is on. Set `false` to never open it, even when `planReview.showSpec` is `file` or `both`. |
| `triageDispatch` | Lets the signal triage subagent run as a subagent at `start` and `done`. The old option name `judgeDispatch` is an alias. It is the only route for the signal triage subagent. The plugin forwards the agent's `triageReplies` (or the old `judgeReplies`). The default is on. Set `false` to add the signals that need a judgment without asking. See [contract §5](../../docs/contract.md#the-judge-through-the-harness). |

## Known limitation

OpenCode runs tool hooks in the order that plugins register them.
A plugin that loads later can change a tool call after ADLC has checked it.
This plugin cannot see that change. Only load plugins that you trust.

## Tests

The tests use a fake OpenCode context, [test/fake-context.mjs](test/fake-context.mjs). They make no model calls.

```sh
cargo test -p adlc-next --test cli -- adapter_ops:: opencode_adapter:: doctor::
cargo test -p adlc-next --test it dispatch_vectors::
cargo test -p adlc-conformance adapter_binary_missing
```

[`index.ts`](index.ts) is a small loader. It registers the OpenCode hooks once and passes each call to
[`undo.mjs`](undo.mjs), which holds what each hook does. When doctor installs a new `undo.mjs`, the loader loads it at
the next hook call, without an OpenCode restart. See
[plugin reload](../../docs/contract.md#check-the-setup-adlc-next-doctor).

Node runs `index.ts` as plain JavaScript, without a TypeScript loader. Without Node, the local shim tests print a
skip. In CI, they fail instead.

The exact adapter rules are in [contract §8](../../docs/contract.md#8-the-adapter).
