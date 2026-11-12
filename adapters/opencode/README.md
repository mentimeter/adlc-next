# OpenCode adapter

For OpenCode 2.x. Put `adlc-next` on `PATH`, then run:

```sh
adlc-next doctor
```

Doctor installs [index.ts](index.ts) and [package.json](package.json) in
`$XDG_CONFIG_HOME/opencode/plugins/adlc-next/`, or `$HOME/.config/opencode/plugins/adlc-next/`.
Run it again to check the install; an unchanged, healthy install ends with `OK`.
OpenCode loads user-level plugin folders automatically. No repository config is needed.

Use `/adlc-next <request>` to start and `/adlc-next` to resume. `settings` and `bug-report` are not built yet.
The `adlc_next` tool forwards `start`, `next`, `done`, `answer`, `status` and `why` to the core.
The core supplies command text, write decisions and session-scoped nudges.

The plugin asks the core before every tool call, including child sessions. It reports
`session.execution.succeeded` as a turn ending. Nudges use `session.synthetic` with `resume: true`;
if delivery fails, the plugin queues a prompt in the same session. Cleanup aborts the event stream and stops the core.
`done` waits for other calls from the same session and message, up to 120 seconds. The core still checks the files.

If the core cannot start or exits, known reads (`read`, `glob`, `grep`, `list`) pass.
All other calls are blocked with installation instructions. `ADLC_NEXT_BIN` can select another binary for testing;
doctor checks the normal `PATH` install.

## Local checks

The fake context in [test/fake-context.mjs](test/fake-context.mjs) matches the Promise plugin API:
tool hooks receive `input`; command executors receive `prompt` and `delivery`; events hold `data.sessionID`;
`session.get` returns `parentID`. These shapes and the event name were checked against local plugin type definitions,
the OpenCode 2.2.7 executable, and the server plugin documentation. No model call is needed.

```sh
cargo test -p adlc-core --test adapter_ops --test opencode_adapter --test doctor
cargo test -p adlc-conformance adapter_binary_missing
```

Node runs the plain JavaScript in `index.ts` through a data URL, without a TypeScript loader.
Without Node, local shim tests print a skip; in CI, they fail instead.
