# Live OpenCode check

## Confirmation follow-up

The confirmation and approval-page paths have scripted coverage, not a new live check. The adapter does not report
`innerToolHooks`: the fake context runs nested calls through hooks, but this document cites no OpenCode source proving
that every inner Code Mode call does so. Check that behavior live and cite the source before reporting the capability.
Commit-with-hooks confirmation remains unavailable.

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

# Re-run through the whole loop

Checked for #99 on 2026-11-13 with **`opencode v2.2.7`**. The release binary was built from `main` at the commit that added the pull-request step (#167). `HOME` was unchanged. Existing provider credentials were used without copying them. The run used the isolation of the first check: a fresh `$TMP`, `XDG_CONFIG_HOME` inside it, an explicit `opencode serve` on a free port, and the shim installed by `adlc-next doctor`.

**Result:** a real model-backed run went from `/adlc-next` to the `pull-request` step. The core named the step's command and **refused to pass it**, because no GitHub token was set. It never got as far as looking for a pull request. The step never passed, by design: the synthetic repository has no GitHub remote, and the check created no repository and pushed nowhere except to a bare `origin` inside `$TMP`.

Not shown by this run:

- **Reviewers, judge and second opinion.** They call the AI Gateway from the core and need `AI_GATEWAY_API_KEY`. The key was unset, so the signal judge fell back to adding `behavior-change` and `unclear-request`, and `review` asked the owner `not-run-review`. The owner answer was `continue`.
- **A pull request.** `GH_TOKEN` was unset on purpose.
- **The gate.** `adlc-next verify` ([contract 10](../../docs/contract.md#10-the-pull-request-gate)) never checked the certificate, because no pull request existed.
- **A hands-off plan.** The owner stand-in answered the handover questions, ran `adlc-next approve` in a pseudo-terminal, committed the plan files by hand and answered `not-run-review` with `continue`.

## Setup

- A synthetic Rust crate with one function, a `tests/` file, a committed `Cargo.lock`, and a bare `origin` in `$TMP` with `origin/HEAD` set. The run happened on a branch named `change`.
- `.adlc/config.json`: `signing.mode` `unsigned`, `test.command` `cargo test --offline`, and every model strength set to `openai/gpt-6-luna`, so planner and builder dispatches used that model.
- `ADLC_NEXT_SETTINGS` empty (defaults). `GH_TOKEN`, `GITHUB_TOKEN`, `GITHUB_REPOSITORY` and `AI_GATEWAY_API_KEY` unset for every nested process.
- The main agent, `title` and `small_model` all used `vercel/openai/gpt-6-luna`.
- The request was `Add pub fn double(x: i32) -> i32 to src/lib.rs, returning x * 2. Put its test in tests/double.rs.`, sent with `POST /api/session/$SESSION/command` (see [non-interactive sends](#sending-adlc-next-without-a-terminal)).

## What happened, step by step

| Step | What the core and the agents did |
|---|---|
| `plan` | The core dispatched a `planner`. The brief did not show the ticket shape, so `done` was refused eleven times, one validator layer at a time. The core handed the plan to the owner three times (`handover-plan`, "retry" or "stop"). The fourth planner dispatch passed. |
| `questions`, `plan-approval` | The missing judge key added `unclear-request`. The run waited for the owner. `adlc-next approve` ran in a pseudo-terminal and wrote the approval statement. |
| `test-first` | A `builder` dispatch wrote the failing test. `done` refused three times with `uncommitted-changes`, naming the plan files. The owner committed them by hand. The test then failed as required, and the files were frozen. |
| `build` | The builder changed `src/lib.rs`. `done` refused once for an uncommitted file, then passed. |
| `static-checks` | `cargo fmt --check` failed on the original synthetic file. A builder dispatch formatted it. |
| `mutation` | The core ran it. Result: 5 total, 5 killed, 0 survived. |
| `review` | The core could not run reviewers without a key and asked `not-run-review`. Answer: `continue`. |
| certificate | The core wrote and pushed `refs/adlc/cert/$RUN` and `refs/adlc/reviewed/$RUN` to the bare `origin` and logged `Certificate refs were pushed.` |
| `pull-request` | See below. |

## The `pull-request` step

The packet asked for exactly this:

```text
Explain the change and its checks in an inline description. Run `gh pr create --head <branch> --title "…" --body "<description>"`, using the run's branch. For an empty description, run `gh pr edit N --body "<description>"`. Pass the description inline; this step may write no file and cannot use heredocs. Keep the head at the certified commit. Do not merge. Call done so the core can check the open pull request.
```

`mayWrite` was empty. The agent ran `gh pr create --head change --title … --body …` twice. The path guard allowed both. `gh` exited with code 4, because `XDG_CONFIG_HOME` hid its login. Nothing reached GitHub. The agent then called `done` three times. Each time the core refused:

```text
not-ready: A GitHub read token is missing.
next: Set GH_TOKEN to a GitHub read token (for example from `gh auth token`), check GITHUB_API_URL and origin, then call done. Pass the pull request description inline with --body "<description>".
```

After the third refusal the core handed the step to the owner (`handover-pull-request`) and `status` reported `waitingFor: owner`. The run did not finish and no `pull-request.json` was written. This is the historical result of that check, not a claim about later credential lookup. The missing-token experience is tracked in #511. The real pull request is the job of #15.

## Verbs and adapter paths

- **`answer`:** accepted `retry`, `continue`. Refused text that was not an option (`not-an-answer`, "the reply must be one of: retry, stop") and an `answer` call with no `question` or `text` (`bad-request`).
- **`status`:** `{"step":"pull-request","waitingFor":"owner","flail":{"count":0,"limit":3},"handover":"…A GitHub read token is missing."}`.
- **`why`:** `why unclear-request` gave `present: true` with the reason `judge unavailable or malformed reply; add conservatively`. `why mutation` gave its signal (`behavior-change`) and reason. `why reviewer.correctness` gave `state: chosen`, reason `signal behavior-change`.
- **Child-session hooks:** the shim asks the core before every call in a subagent session too, passing the parent session. The log has a `session-adopted` event each time the open step moved between the main session and a subagent session. A probe subagent that tried to edit `src/lib.rs` during `pull-request` was denied with the core's message: ``Step `pull-request` may write no files; `src/lib.rs` is outside it. Do not write files in this step; call next to see the open step.`` The file stayed unchanged.
- **Missing binary:** with `ADLC_NEXT_BIN` pointing at a path that does not exist, a `read` of `src/lib.rs` passed. A shell write was blocked with `adlc-next is unavailable. To repair it, install adlc-next, put it on PATH, then run adlc-next doctor.` The file was not created. `start` returned the same message.
- **Queued-prompt fallback:** in a separate server, a copy of the installed shim in `$TMP` had `session.synthetic` forced to throw. After `start` and a one-word turn, three turn ends delivered the core's nudge (`The open step is `plan`. …`) as ordinary **user** messages through `session.prompt` with `delivery: "queue"`, and each resumed the agent. In the main run the same nudges arrived as `synthetic` messages. The forced failure is the only change to the shim; it is not a way OpenCode fails on its own.

## Sending `/adlc-next` without a terminal

- `opencode run "/adlc-next <request>"` does **not** expand the command. 2.2.7 has no `--command` flag on `run`. The text goes to the model as plain chat. The agent still called `adlc_next start`, but the request it passed kept the `/adlc-next ` prefix.
- The command callback runs only through the server route. With a server started with a **known** `OPENCODE_SERVER_PASSWORD` (the CLI rejects the generated one), this works:

  ```sh
  H="x-opencode-directory:$REPO"
  opencode api --server "$SERVER" POST "/api/session/$SESSION/command" \
    -H "$H" -H "content-type:application/json" \
    -d '{"name":"adlc-next","text":"<request>"}'
  ```

  It returns HTTP 204 and schedules the turn. The first user message starts `Call adlc_next with action start and the following request, word for word.` This answer is also posted on #14 for the install command.

## Model behavior

- A dispatched subagent has no memory of the ticket shape, so a cheap planner needed several tries (see #173).
- In one extra probe the main agent answered a handover question (`stop`) itself instead of relaying it to the owner. The core accepted it, as it cannot tell who typed an answer (#62).
- The agent's first planner dispatch, and the first one of a later fresh turn, used the model `openai/gpt-6-luna` and the agent `planner`. OpenCode rejected both (`Model … is not available`, `Unknown agent: planner`). The agent recovered with `vercel/openai/gpt-6-luna` and the `general` agent (#175).

## Issues found

| What | Where |
|---|---|
| The plan brief does not show the ticket or spec shape | #173, fixed in #176 (merged as `e7c4742`) |
| Plan files are never committed, so `test-first` cannot be recorded, and the guard refuses `git add` of them | #174: planning now requires scoped agent commits; see the scripted check below |
| The dispatch packet names a model and role that OpenCode rejects | #175: harness-ready mapping has scripted coverage; pending a live re-run |
| The `pull-request` refusal tells the agent to set `GH_TOKEN`, which only the owner can do, and the flail limit hands over after three identical refusals | #511 tracks the missing-token experience |

## Cost

OpenCode reported about **$0.09** across 17 sessions: the main session, every planner and builder subagent, and the probes above. The core's `spend.jsonl` has no entries, because the core itself made no provider calls: `AI_GATEWAY_API_KEY` was unset. All agent turns used `vercel/openai/gpt-6-luna`.

## Planning commit regression check

Issue #174 adds a scripted, Serve-driven check in
[`commit_plan_files.rs`](../../crates/adlc-core/tests/commit_plan_files.rs). This is not another live model run.
The check follows `plan` → `questions` → owner approval → `test-first` → `build`.
It sends each planning commit command through `tool-before`, then executes only the allowed command.
The first dirty planning `done` refuses without a flail. The agent commits the named run folder and calls `done`
again. Ticket and signals bytes stay unchanged across that retry. Plan files remain clean before the builder starts.

For the next live run, follow the packet's `git add -- .adlc/changes/$RUN` and
`git commit -m "Plan files" -- .adlc/changes/$RUN` from the repository root, as separate shell calls.
If `done` reports `uncommitted-changes` after updating run fields, repeat both commands and `done` in the same
planning step. Do not ask the owner to commit these files later in `test-first`.

## Cleanup

The explicit servers were stopped and `$TMP` was removed. No credentials, raw transcripts or server passwords were kept or committed.

## Dispatch mapping regression check

Issue #175 adds [dispatch vectors](../../conformance/vectors/adapter/dispatch.jsonl), core lifecycle checks and a
scripted shim check for the session provider, the adapter-config fallback and missing-provider actions. These are
not a live model-backed run. The shim now forwards naming facts; the core returns separate `gatewayModel`/`role`
and harness-ready `model`/`agent`, with the role at the start of the brief when the agent is `general`.

**Pending a live re-run:** dispatch the packet as given. Confirm that the session exposes `model.providerID`, or set
the plugin option `modelProvider` before the run. Check `planner` and `builder` packets use that provider prefix and
`agent: general`, without a rejected first attempt or a guessed replacement. Resume with `next` after changing the
adapter report and check the saved mapping is replaced. Keep the earlier live evidence above as history, not proof
of this fix.
