# OpenCode adapter

Start with the [getting-started guide](../../docs/getting-started.md) for installation and a first run.

For OpenCode 2.x. Put `adlc-next` on `PATH`, then run:

```sh
adlc-next doctor
```

Doctor installs [index.ts](index.ts), [package.json](package.json), and `binary.json` in
`$XDG_CONFIG_HOME/opencode/plugins/adlc-next/`, or `$HOME/.config/opencode/plugins/adlc-next/`.
It also installs the [report skill](skills/adlc-next-report-issue/SKILL.md) in the config folder's `skills/` directory.
It installs the personal settings skill at `skills/adlc-next-user-config/SKILL.md` under the same config folder.
Relative `XDG_CONFIG_HOME` values are ignored. On Windows, `USERPROFILE` replaces an unset `HOME`.
The selected config folder must be absolute and contain no `..` components.
OpenCode 2.2.7 reads a non-empty `OPENCODE_CONFIG_DIR` first, then a non-empty
`XDG_CONFIG_HOME` joined with `opencode` (including relative values), then the home folder's
`.config/opencode` (on Windows, `USERPROFILE` takes priority over `HOME`).
Doctor warns when that folder differs from its install folder; it does not move the install or fail the check.
Unset the override or align the config folders, then run doctor again.
Run it again to check the install; an unchanged, healthy install ends with `OK`.
OpenCode loads user-level plugin folders automatically. No repository config is needed.

Use `/adlc-next <request>` to start and `/adlc-next` to resume. With no run and committed work ahead of the base,
`/adlc-next` returns the core's next action: call `start` without `request` to check that existing work.
For a new request, the core's `command` reply carries `request`; the adapter passes it to `start` word for word,
even if the agent paraphrases or omits it. A command without a request (resume, settings, `bug-report`) clears it.
`/adlc-next <request>` also starts existing work on a qualifying branch with unchecked commits. The request is
the intent, with no intent question, and may ask for extra work beyond those commits.
The tool accepts a no-request start; its first plan packet asks for `done` before the core dispatches the planner.
See [the existing-work rules](../../docs/contract.md#72-for-the-agent).
Use `/adlc-next bug-report` to load and follow the `adlc-next-report-issue` skill without starting a run.
Use the `adlc-next-user-config` skill to view or change personal settings.
The `adlc_next` tool forwards `start`, `next`, `done`, `answer`, `confirm`, `status` and `why` to the core.
The core supplies command text, write decisions and session-scoped nudges.

To stop an open run, ask the agent to request `confirm` with kind `stop`, or type `adlc-next stop` in a terminal and
confirm with `stop`. Use `--run ID` from another branch or worktree in the same clone. The `stop` command itself is not
an agent action or a serve operation, and the guard denies agent calls to it, including shell wrappers. The confirmation
prompt performs no action until the owner presses the exact option on the core's page. Stopping releases this run's guard, not any other
open run's guard. See [the contract](../../docs/contract.md#71-for-people).

On `start` and `next`, the shim reports harness naming separately from capabilities. It forwards the session's
`model.providerID`, reports provider-prefix model naming and the `general` default agent. It forwards the selected
provider's `baseURL` as `modelBaseURL`, stripped to origin and path, when available. The core produces
harness-ready `dispatch.model` and `dispatch.agent`; `gatewayModel` and `role` keep the workflow names. Pass the
harness-ready fields and brief as given. Never search the model list or substitute another model or variant;
if the harness refuses the named model, call `next` and relay the refusal. Follow `unmapped` actions before dispatching.

If your session does not expose a provider, set the adapter's `modelProvider` plugin option in OpenCode config:

```json
{"plugins":[{"package":"/absolute/path/to/opencode/plugins/adlc-next","options":{"modelProvider":"bridge"}}]}
```

Use your configured provider id instead of `bridge`. The session provider takes precedence. With neither source,
the core returns `model: null` and a repair action; it never assumes a provider. Call `next` after repair to replace
the run's saved report. The dispatch fix has scripted coverage and is **pending a live re-run**.

At `plan-approval` the packet carries `approvalPrompt` and, when it can pass the guard, `approvalPage`. Both show the
covered plan and away-answer notice. The agent uses the exact arguments. The plugin forwards each completed `question`
or rendered-page result to `adlc-next approve --chat`; the core decides what it means. Returned text replaces a
question result or is appended to a page result, so the page's answer remains available. An approval page signs only
on the current page's `Approve` choice, after the existing approval
checks. Other pages sign nothing. A nonempty approval-page note goes to the judge.

The `confirm` action returns `confirmPrompt` and `confirmPage`; it does not perform the action. Only an exact button
on the current core page confirms once. An answered question form never confirms; show the page or use a terminal.
Away answers must be off. A child's request requires an ancestor to answer. An unreadable run state cannot be archived
through chat; the owner must move that run folder manually.
Commit-with-hooks confirmation is not available; keep the normal hook-free or terminal path. A guarded-setting name in a
`gh issue list` search is still denied: the settings guard cannot establish that call as a data-only shell command.

The plugin asks the core before every tool call, including child sessions. It reports
`session.execution.succeeded` as a turn ending. Nudges use `session.synthetic` with `resume: true`;
if delivery fails, the plugin queues a prompt in the same session. Cleanup aborts the event stream and stops the core.
After a turn ends, the plugin reports new or changed assistant-message usage without waiting for it. When
`subagent` returns a child session ID, the plugin reports the dispatch and a hash of its prompt, not the prompt.
See [Run usage](../../docs/decisions/run-usage.md) for how the core counts the reports; `status` shows the summary.
At `questions` and `plan-approval` the core denies Code Mode `execute`, except one literal
`search({"namespace":"openchamber"})` call or one literal `tools.openchamber({...})` call with a read-only session action
such as `session.list` ([contract §8](../../docs/contract.md#8-the-adapter)). It checks the outer `execute` call and the nested `openchamber` call.
The adapter does not report `innerToolHooks`: the fake context models nested hooks, but no cited OpenCode source here
proves that every inner call runs one. A manual live check remains a follow-up. `adlc_next` is a direct tool, outside Code Mode. `done` waits for other calls from the same session and message,
up to 120 seconds. It does not wait for the outer Code Mode `execute` wrapper. Only entries whose before-hook
has not allowed the call expire after 10 seconds. Admitted calls stay tracked until they finish or the 120-second
`done` wait ends. A later hook can reject an admitted call without an after-hook, so such an orphan may delay one
`done` up to that cap. The wait clears the message's entries even when cancelled. The core still checks the files
and returns `not-ready` if work has not reached disk.

If the core cannot start, exits, sends an invalid reply, or stops answering, known reads
(`read`, `glob`, `grep`, `list`) pass. The plugin finds the Git common directory from the project's real path, not
the session's folder. It blocks other tools if `GIT_DIR` or `GIT_COMMON_DIR` is set and does not read
`GIT_CEILING_DIRECTORIES`. It checks only ticket-id run entries. Other tools are blocked unless all those runs are
`finished` or `stopped`, or there are no runs. If Git metadata or a run entry is unreadable, tools stay blocked.
When tools still work, each session gets one notice per outage. The `adlc_next` tool and `/adlc-next` commands still
need the core. A failed spawn gives installation instructions. If the core started and then failed, run
`adlc-next doctor`. The plugin retries on a later call at least five seconds after the failure. Restart OpenCode
only if the problem persists. A core failure drops pending away-mode wake timers. After recovery, the next turn end
in each session lets the core schedule a new wake if needed.
Only the oldest pending request runs a timer: 10 seconds until the core supplies a limit or replies.
After preflight, the core can send a limit for model calls or a long step check.
If `start` or `done` reaches publication to `origin`, the core can send a separate publication limit.
Queued requests get their full timeout once earlier replies arrive; waiting behind `done` does not use it up.
A reply for a non-head request does not extend the oldest request's clock.

Doctor writes the absolute path to `binary.json` beside the installed plugin. It keeps an absolute `PATH` entry
when that entry selects the running binary, so a stable symlink can follow an upgrade. The shim uses
`ADLC_NEXT_BIN` first, then the pin. If the pin is missing, invalid, or does not point to a regular file, the
shim looks up `adlc-next` on **OpenCode's own `PATH`**. Run doctor again if you need to refresh the pin.
Doctor cannot inspect the running server's `PATH`. On macOS, it reports when the default desktop `PATH`
(`/usr/bin:/bin:/usr/sbin:/sbin`) would not find this `adlc-next`. The pin works without that `PATH` entry.

## Known limitation

OpenCode 2.2.7 runs tool hooks in registration order. A later before-hook can rewrite a call **after the core has
checked it**. This shim cannot validate that later version of the call. Only load plugins you trust to preserve
the checked tool name and arguments.

## Next to the earlier process tool

Some repositories also use an earlier process tool. It keeps its settings in `.adlc/config.json` and its plugins in
`.opencode/plugins/`.

Both tools load. adlc-next's user-level plugin registers first; the repository's project plugins load after it.
See [Known limitation](#known-limitation) for later hooks that rewrite calls. In the trial for issue #237, none of the
earlier process tool's plugins refused or rewrote an adlc-next call.

Both tools share [`.adlc/config.json`](../../docs/contract.md#12-settings-and-policy) and accept each other's
top-level keys. adlc-next needs its own sections there, such as `test.command` for TypeScript.
The earlier process tool's pull request check and CLI treat that file as immutable in a pull request.
Land adlc-next's sections on the default branch first, through a route the repository's code owners accept.
Expect that check to flag any later edit to the file.

adlc-next does not yet manage worktrees; the
[contract defaults to reuse](../../docs/contract.md#12-settings-and-policy). Until it does, do not start a run on a branch where
the earlier tool has an open ticket or has registered the branch, because some of its plugins react to the branch or
the ticket. Watch for the earlier process tool's triggers:

- When the earlier tool's enforcement switch is on and one of its tickets is open, one of its plugins refuses every
  `adlc_next` call and most shell commands. Turn enforcement off before you start an adlc-next run.
- On branches the earlier tool has registered, one of its plugins can write log files into the working tree.
  adlc-next's `done` then refuses with `uncommitted-changes`.
- Its review-dispatch guard refuses any shell command or Code Mode code containing `/api/session` even as plain text.
  Do not drive a nested OpenCode server from inside a guarded session.
- Its timing plugin reads adlc-next run ids (`T-` followed by a ULID) as its own ticket ids.
  It writes timing files under the person's home folder. This is harmless.

The earlier process tool's pull request check covers adlc-next pull requests because they change the
[change folder under `.adlc/`](../../docs/contract.md#2-what-lives-where).
If the pull request's author is not among the authors its check is set to cover, only its integrity check runs.
It passes unless the pull request changes `.adlc/config.json`.
For covered authors, its ticket and review checks fail with "No ADLC ticket": it does not read adlc-next's
ticket or certificate. That failure is advisory unless the repository makes the check required.
There is no per-pull-request skip today. The fix belongs to the earlier process tool.

The repository's own checks still apply, such as a pull request title rule.
Give the agent that rule when you start the run.

## Local checks

See the [live OpenCode check](live-check.md) for the recorded model-backed adapter run and its stopping point.

The fake context in [test/fake-context.mjs](test/fake-context.mjs) matches the Promise plugin API:
tool hooks receive `input`; command executors receive `prompt` and `delivery`; events hold `data.sessionID`;
`session.get` returns `parentID` and, when set, `model.providerID`; `ctx.options` holds adapter config.
The existing hook shapes and event name were checked against local plugin type definitions,
the OpenCode 2.2.7 executable, and the server plugin documentation. No model call is needed.

```sh
cargo test -p adlc-core --test adapter_ops --test opencode_adapter --test doctor
cargo test -p adlc-core --test adapter_ops dispatch_vectors
cargo test -p adlc-core --test dispatch_vectors # Same vectors over Serve; no model call.
cargo test -p adlc-conformance adapter_binary_missing
```

Node runs the plain JavaScript in `index.ts` through a data URL, without a TypeScript loader.
Without Node, local shim tests print a skip; in CI, they fail instead.
