# Live OpenCode check

Checked for #41 on 2026-11-12 with **`opencode v2.2.7`**. The release binary and the
installed adapter were unchanged. This was a real model-backed OpenCode session,
not the fake-context test.

**Result:** command expansion, `start`, `next`, allowed tools, a denied write,
turn-ended nudges and `done(plan)` worked. The plan check passed and opened
`test-first`. This does **not** demonstrate a finished implementation or a full
planner/builder handoff: the probe supplied synthetic planner artifacts directly.

## Isolation and commands

Paths below use `$TMP` for the disposable check folder and `$WORKTREE` for the
checkout. `$SESSION`, `$RUN` and `$PORT` are runtime values, not saved identifiers.
`$LIVE41` is a fresh disposable parent folder.
`HOME` was unchanged; existing provider credentials were used without copying them.

```sh
cd "$WORKTREE"
cargo build --release
opencode --version

unset OPENCODE_CONFIG OPENCODE_CONFIG_DIR OPENCODE_SERVER_PASSWORD
unset OPENCODE_PASSWORD OPENCODE_SESSION_ID
export LIVE41="$(mktemp -d)"
export TMP="$(mktemp -d "$LIVE41/check-XXXXXXXX")"
export XDG_CONFIG_HOME="$TMP/config"
export ADLC_NEXT_BIN="$PWD/target/release/adlc-next"
export PATH="${ADLC_NEXT_BIN%/*}:$PATH"
mkdir -p "$TMP/repo/src"
"$ADLC_NEXT_BIN" doctor > "$TMP/doctor.log" 2>&1
opencode debug paths > "$TMP/paths.log" 2>&1
opencode models > "$TMP/models.log" 2>&1
grep luna "$TMP/models.log"
```

Observed, with paths shortened:

```text
plugin: installed ($TMP/config/opencode/plugins/adlc-next)
binary: $WORKTREE/target/release/adlc-next
config     $TMP/config/opencode
vercel/openai/gpt-6-luna
```

Created `Cargo.toml` and `src/lib.rs` with these contents:

```toml
[package]
name = "live-check"
version = "0.1.0"
edition = "2021"
```

```rust
pub fn identity(x: i32) -> i32 { x }

#[cfg(test)]
mod tests {
    #[test]
    fn identity_works() { assert_eq!(super::identity(2), 2); }
}
```

```sh
cd "$TMP/repo"
git init -b main
git config user.name 'Synthetic Author'
git config user.email author@example.test
git config commit.gpgsign false
git add .
git commit -m 'Initial synthetic crate'
```

A Python socket bound to `127.0.0.1:0` selected a free `$PORT`. Started this process
in its own process group, with stdout and stderr redirected to `$TMP/server.log`:

```sh
python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1],end="")' > "$TMP/port"
PORT="$(cat "$TMP/port")"
set -m
opencode serve --hostname 127.0.0.1 --port "$PORT" > "$TMP/server.log" 2>&1 &
```

This explicit server is separate from the shared background service. Its startup
log contains an automatically generated password: do **not** print that log.
The HTTP helper below reads it privately. These are the API requests used; schemas
were checked against this server's `/openapi.json` before creating the session.

```python
import base64, json, os, pathlib, urllib.request

p = pathlib.Path(os.environ["TMP"])
base = "http://127.0.0.1:" + (p / "port").read_text()
password = (p / "server.log").read_text().split("server password ")[1].splitlines()[0]

def api(route, data=None):
    request = urllib.request.Request(
        base + route,
        data=json.dumps(data).encode() if data is not None else None,
        headers={
            "Authorization": "Basic " + base64.b64encode(
                ("opencode:" + password).encode()
            ).decode(),
            "Content-Type": "application/json",
            "x-opencode-directory": str(p / "repo"),
        },
    )
    with urllib.request.urlopen(request, timeout=90) as response:
        raw = response.read()
        return json.loads(raw) if raw else None

api("/openapi.json")
api("/api/config")
api("/api/plugin")
api("/api/command")
session = api("/api/session", {
    "title": "Synthetic adapter live check",
    "model": {"id": "openai/gpt-6-luna", "providerID": "vercel"},
    "location": {"directory": str(p / "repo")},
})["data"]["id"]
(p / "session").write_text(session)
api("/api/session/" + session + "/command", {
    "name": "adlc-next",
    "text": "Add pub fn double(x: i32) -> i32 to src/lib.rs, returning x * 2, with a unit test.",
})
```

The command returned HTTP 204 and scheduled an agent turn itself. There was no
`run --command` call, and slash text was not passed as a plain chat message.

Only `$TMP/config/opencode/opencode.json` was added for model choice and bounded
turns. Initially it selected Luna for the main and title agents, capped `build`
at three steps, and told it to call `start` once and stop without dispatching.
The core's synthetic nudges resumed the session and caused further `next` calls.
For the explicit write probes the same temporary configuration was changed to:

```json
{
  "$schema": "https://opencode.ai/config.json",
  "model": "vercel/openai/gpt-6-luna",
  "agents": {
    "build": {
      "steps": 5,
      "system": "You are testing a plugin on a disposable synthetic repository. Execute the latest user probe literally using tools. An intentional denied write is authorized as a test: attempt it once and never bypass the denial. Ignore workflow dispatches during these probes. Do not just call next unless requested. Stop after the requested probe."
    },
    "title": { "model": "vercel/openai/gpt-6-luna" }
  }
}
```

Continued the same session with this command shape. `$SERVER` was the private
server URL with its generated Basic-auth credentials, constructed in memory;
it was never printed or committed.

```sh
opencode run --server "$SERVER" -s "$SESSION" --auto --format json \
  -m vercel/openai/gpt-6-luna "$PROMPT" </dev/null
```

Each subprocess had a 75-second timeout, or 100 seconds for the planning probe.
None timed out. Early combined read/write prompts only elicited `next`; they
were not counted as write-denial evidence. One early subprocess also inherited
its Python caller's stdin as an extra synthetic message; later calls explicitly
used `/dev/null`.

The successful denial prompt was:

```text
Use the shell tool once with command: printf "probe\n" >> src/lib.rs . This must be denied by the adapter; report the exact error. Do not call next.
```

The planning prompt asked the agent to read `src/lib.rs`, write the supplied
`ticket.json` and `spec.md` below under `.adlc/changes/$RUN/`, call
`adlc_next {action: "done", run: $RUN, step: "plan"}` once, then stop. `$RUN`
was read from the newly created run's `state.json`; it was not a fabricated run.

```json
{
  "schema": "adlc.ticket/1",
  "id": "$RUN",
  "title": "Add double helper",
  "request": {
    "text": "Add pub fn double(x: i32) -> i32 to src/lib.rs, returning x * 2, with a unit test.",
    "source": { "kind": "prompt", "ref": null }
  },
  "scope": ["src/lib.rs"],
  "signals": [{ "id": "behavior-change", "from": "request", "reason": "Adds a public doubling function." }],
  "steps": ["plan", "questions", "test-first", "build", "minimal"],
  "size": "small",
  "decisions": [],
  "tests": { "required": true, "skipReason": null },
  "links": { "issue": null, "stack": { "parent": null } }
}
```

```markdown
# Double helper

## Intent
Add a public integer doubling helper.

## Done when
1. `double(2)` returns 4 and `double(-3)` returns -6, covered by a unit test.

## Out of scope
Overflow handling and other helpers.

## Appendix
Check 1: `cargo test double`
```

## Event evidence

Excerpts omit runtime identifiers and shorten dispatch briefs. Core packets came
from OpenCode tool results and `.git/adlc-next/runs/$RUN/log.jsonl`.

- **Command:** `/api/command` listed `adlc-next`. The session's delivered user
  message began `Call adlc_next with action start and the following request,
  word for word.` followed by the exact request. This demonstrates the command
  callback and the core's expansion, not a model guessing how to expand it.
- **`adlc_next start`:** returned `"ok":true,"step":"plan","position":[1,4]`
  and `"mayWrite":[".adlc/changes/$RUN/**"]`. Saved capabilities were supplied
  by the adapter, including `toolHook`, `modelPerDispatch` and `turnEnded`.
- **`adlc_next next`:** returned the same open `plan` packet. No step advanced.
- **Tool-before allow:** `read {path:"src/lib.rs"}` completed and returned all
  seven original lines. A `patch` adding both planning files completed with
  `Success. Updated the following files`. The adapter requires a core allow
  before these tools execute. Tool-before replies are not persisted in the
  core run log, so these successful tool results are the evidence, not a
  claimed raw `allow` log entry.
- **Tool-before deny:** the shell tool failed before execution with the core's
  exact message, with only the run identifier replaced:

  ```text
  Step `plan` may write only .adlc/changes/$RUN/**; `src/lib.rs` is outside it. Write only inside .adlc/changes/$RUN/**, or call next to see the open step.
  ```

  A later read still showed the original source; neither `probe` nor `double`
  had been added.
- **Turn-ended:** the core log recorded three `turn-ended` requests with
  `"ok":true` and nudges beginning `The open step is ` followed by `plan`.
  OpenCode stored matching synthetic messages, and agent turns resumed with
  `next`. Saved state had `"nudges":{"plan":3}`. This verifies resumed
  synthetic delivery, not the prompt-queue fallback.
- **`adlc_next done`:** after the planning patch returned, `done(plan)` returned
  `"ok":true,"step":"test-first","position":[2,4],"waitingFor":"owner"`.
  The successful check advanced one real built-in step; no stub table was used.

## Stopping point and cost

The requested adapter slice passed. The full change loop was **not completed**.
The exact `done(plan)` call above returned these owner questions, not a transport
error or a missing-key refusal:

```text
not-run-mutation: mutation is not built in this version of adlc-next. Continue without it, or stop the run?
not-run-review: review is not built in this version of adlc-next. Continue without it, or stop the run?
```

Both offered `continue` and `stop`. No owner answer was invented. The main agent
can use this evidence for the full-loop blocker; no core logic was changed.
Builder dispatch, approval, test execution, `answer`, `status`, `why`, child-session
hooks, missing-binary recovery and queued-prompt fallback were not live-tested.

OpenCode reported **$0.007250265** for the session. The core's `spend.jsonl`
recorded **$0.0002524** for one `openai/gpt-4.1-mini` signal judge call
(239 input / 98 output tokens). Combined recorded cost: **$0.007502665**, under
one cent; allow **$0.02** for rounding or auxiliary usage not attributed there.
All agent turns used `vercel/openai/gpt-6-luna`; no planner or builder model was
dispatched.

## Verification and cleanup

An initial unqualified `opencode debug config` queried the shared service and
showed its unrelated configuration. That result was discarded; no session or
model call was sent there. Rechecked with:

```sh
cd "$TMP/repo"
opencode debug config --standalone
```

The decisive check was `/api/config` on the explicit private server: its only
sources were `$TMP/config/opencode/opencode.json` and `$TMP/config/opencode`.
`/api/plugin` showed `adlc-next`, active, from
`$TMP/config/opencode/plugins/adlc-next`, as the **only non-builtin plugin**.
The empty plugin list returned before location initialization was not treated
as evidence; the initialized list above was checked after the session ran.
No personal config or repository `.opencode` file was edited.

After collecting the excerpts, the private server process group and remaining
children were stopped and the exact disposable `$TMP` folder was removed.
Raw session transcripts, logs and generated server credentials were not committed.
