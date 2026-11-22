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
- Pass `AI_GATEWAY_API_KEY` and a GitHub token (`GH_TOKEN`) into that server's environment only.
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

## Known gaps in isolation

- `XDG_CONFIG_HOME` does not hide skills installed under your home folder.
- The server shares OpenCode's data folder. Filter sessions by the clone's folder when you count turns and spend.
