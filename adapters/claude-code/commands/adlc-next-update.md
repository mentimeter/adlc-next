---
description: Install a new adlc-next core from a release, main or a branch
argument-hint: [release [vX.Y.Z] | main | branch <name>]
---

The owner asks to install a new adlc-next core. The target is below. In Claude Code, the `adlc_next` tool has no
confirmation page, so run `adlc-next update` in the shell. Without a terminal it installs the target that it names,
without a question.

| Target below | Shell command |
|---|---|
| Empty or `release` | `adlc-next update` |
| `release v1.2.3` | `adlc-next update v1.2.3` |
| `main` | `adlc-next update main` |
| `branch <name>` | `adlc-next update '<name>'` |

- A branch build needs Rust and can take minutes. You may run it in the background.
- When the command refuses `update-older`, the target is older than the running core. Install nothing else. Tell the
  owner to run the same `adlc-next update` command in a terminal, where it asks them first.
- For `pr <number>` or `local <path>`, install nothing. Tell the owner that only the core's confirmation page builds a
  pull request or a local clone, and that they can type `/adlc-next-update` with that target in an OpenCode chat of
  this repository.
- For any other target, install nothing, and ask the owner which release or branch they want.

Then tell the owner the result in one or two sentences, with the version line that the command prints. Tell them to
start a new Claude Code session, so its hooks use the new core.

Target:

$ARGUMENTS
