# OpenCode adapter

For OpenCode 2.x. Put `adlc-next` on `PATH`, then run:

```sh
adlc-next doctor
```

Doctor installs [index.ts](index.ts) and [package.json](package.json) in
`$XDG_CONFIG_HOME/opencode/plugins/adlc-next/`, or `$HOME/.config/opencode/plugins/adlc-next/`.
Relative `XDG_CONFIG_HOME` values are ignored. On Windows, `USERPROFILE` replaces an unset `HOME`.
The selected config folder must be absolute and contain no `..` components.
OpenCode 2.2.7 reads a non-empty `OPENCODE_CONFIG_DIR` first, then a non-empty
`XDG_CONFIG_HOME` joined with `opencode` (including relative values), then the home folder's
`.config/opencode` (on Windows, `USERPROFILE` takes priority over `HOME`).
Doctor warns when that folder differs from its install folder; it does not move the install or fail the check.
Unset the override or align the config folders, then run doctor again.
Run it again to check the install; an unchanged, healthy install ends with `OK`.
OpenCode loads user-level plugin folders automatically. No repository config is needed.

Use `/adlc-next <request>` to start and `/adlc-next` to resume. `settings` and `bug-report` are not built yet.
The `adlc_next` tool forwards `start`, `next`, `done`, `answer`, `status` and `why` to the core.
The core supplies command text, write decisions and session-scoped nudges.

On `start` and `next`, the shim reports harness naming separately from capabilities. It forwards the session's
`model.providerID`, reports provider-prefix model naming and the `general` default agent. The core produces
harness-ready `dispatch.model` and `dispatch.agent`; `gatewayModel` and `role` keep the workflow names. Pass the
harness-ready fields and brief as given. Do not guess replacements. Follow `unmapped` actions before dispatching.

If your session does not expose a provider, set the adapter's `modelProvider` plugin option in OpenCode config:

```json
{"plugins":[{"package":"/absolute/path/to/opencode/plugins/adlc-next","options":{"modelProvider":"bridge"}}]}
```

Use your configured provider id instead of `bridge`. The session provider takes precedence. With neither source,
the core returns `model: null` and a repair action; it never assumes a provider. Call `next` after repair to replace
the run's saved report. The dispatch fix has scripted coverage and is **pending a live re-run**.

The plugin asks the core before every tool call, including child sessions. It reports
`session.execution.succeeded` as a turn ending. Nudges use `session.synthetic` with `resume: true`;
if delivery fails, the plugin queues a prompt in the same session. Cleanup aborts the event stream and stops the core.
`adlc_next` is a direct tool, outside Code Mode. `done` waits for other calls from the same session and message,
up to 120 seconds. It does not wait for the outer Code Mode `execute` wrapper. Only entries whose before-hook
has not allowed the call expire after 10 seconds. Admitted calls stay tracked until they finish or the 120-second
`done` wait ends. A later hook can reject an admitted call without an after-hook, so such an orphan may delay one
`done` up to that cap. The wait clears the message's entries even when cancelled. The core still checks the files
and returns `not-ready` if work has not reached disk.

If the core cannot start, exits, sends junk or an unknown reply id, or stops answering, known reads
(`read`, `glob`, `grep`, `list`) pass. All other calls are blocked. A failed spawn gives installation instructions;
a core that started but failed tells you to run `adlc-next doctor` and restart OpenCode.
Only the oldest pending request runs a timer: 10 seconds, or 10 minutes for `done`'s step check.
Queued requests get their full timeout once earlier replies arrive; waiting behind `done` does not use it up.
A reply for a non-head request does not extend the oldest request's clock.

The shim resolves `adlc-next` through **OpenCode's own `PATH`**. A GUI launch can have a different `PATH` from
your shell. `ADLC_NEXT_BIN` overrides that lookup; an absolute binary path avoids the difference.
Doctor checks the `PATH` of the process that runs doctor, not a running OpenCode process.

## Known limitation

OpenCode 2.2.7 runs tool hooks in registration order. A later before-hook can rewrite a call **after the core has
checked it**. This shim cannot validate that later version of the call. Only load plugins you trust to preserve
the checked tool name and arguments.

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
cargo test -p adlc-conformance adapter_binary_missing
```

Node runs the plain JavaScript in `index.ts` through a data URL, without a TypeScript loader.
Without Node, local shim tests print a skip; in CI, they fail instead.
