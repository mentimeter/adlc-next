# A live run with real models

The conformance suite uses scripted stand-ins for the models. This page describes the last test layer:
a whole run with real models, from request to a verified pull request.

Do a live run before a release, or after a change to the core loop, the adapter or the gate.

## Setup

Isolate the run from your own OpenCode setup:

- Make a fresh clone of the target repository in a temporary folder, on a new branch.
- Point `XDG_CONFIG_HOME` at a fresh folder. Run `adlc-next doctor` there, so that it installs the adapter into
  that folder only.
- Start OpenCode with `opencode serve` on `127.0.0.1`, with a random port and a password, in its own process group.
- Pass the model key that OpenCode needs and a GitHub token (`GH_TOKEN`) into that server's environment only.
- Use a release build of the binary: `cargo build --release --locked`.
- Set a spend limit for the run.

Warm the clone before the run. Install dependencies and build the tests once. A cold build can use most of a step's
time budget.

Run one live run per machine at a time. Two runs on one machine can make steps time out.

## During the run

- Send `/adlc-next <request>` to the server. Pick a small, real change.
- Answer questions and approve the plan as the owner would. Do not let an agent approve for you.
- Watch the run's log. Report a run whose log has not changed for 15 minutes.
- Check spend on a timer.

## After the run

1. Check that the run opened a pull request at the certified commit.
2. Run the gate on it with `GITHUB_TOKEN` set:

   ```sh
   adlc-next verify --base origin/main --head HEAD --pr <number> --repo <owner/name> --mode enforce
   ```

3. Record the result in the pull request or issue that asked for the live run:
   the binary commit, the furthest step, any stall, the turns and the spend.
4. File each stall as a bug, with `adlc-next report` output.
5. Stop the server and delete the temporary folders.

## A live run in OpenChamber

[OpenChamber](https://github.com/openchamber/openchamber) is a desktop and web interface for OpenCode. It starts its
own OpenCode server. A run in OpenChamber checks what the server route does not: the command list, child-session
views, the question prompt, notifications and restarts.

A person does this run. An agent cannot click in OpenChamber, answer an owner question or approve a plan.

### Before the run

1. Quit OpenChamber. Run `adlc-next doctor` in a terminal, so that the plugin is current.
2. Start OpenChamber and add the clone as a project. OpenChamber uses your own OpenCode config folder, so
   `XDG_CONFIG_HOME` does not isolate this run.
3. In OpenChamber's terminal, run `adlc-next doctor` in the clone. Check that it prints
   `harness: openchamber (OPENCHAMBER_RUNTIME is set)`.
4. Record these versions:

   | Version | Where to read it |
   |---|---|
   | OpenChamber | OpenChamber's About window |
   | OpenCode server | OpenChamber's settings, or the server that OpenChamber started |
   | `adlc-next` | `adlc-next --version` in OpenChamber's terminal |

### During the run

1. Open a new session. Type `/` and check that `adlc-next` is in the command list.
2. Send `/adlc-next <request>`.
3. Check that the planner and the builder each show as a child session under the run's session.
4. Answer each owner question in OpenChamber's question prompt, not in the chat. Record whether OpenChamber showed a
   notification for it.
5. When the core asks for plan approval, check that the chat shows the plan once, without ids or digests, that the spec
   opens, and that one prompt asks `Approve the plan above?`. Pick **Approve**, or run `adlc-next approve` in a
   terminal in the clone.
6. In a later step, while the builder works, record `adlc-next status --json`. Quit OpenChamber completely, then
   start it again.
7. Open the same session and send `/adlc-next` without a request. Check that `adlc-next status --json` names the same
   run and step as before, and that the run continues.
8. Let the run reach the pull request.

### After the run

Follow [after the run](#after-the-run). Also record the versions, the child sessions, the question prompts, the
notifications and the restart result. Attach screenshots of the command list, the child sessions and the question
prompt.

## Known gaps in isolation

- `XDG_CONFIG_HOME` does not hide skills installed under your home folder.
- The server shares OpenCode's data folder. Filter sessions by the clone's folder when you count turns and spend.
