# Decision: shell completion asks the binary

## Context

People type verbs, flags, question ids, step names and setting values by hand. Shells complete words on Tab.
A completion script that lists the words itself falls behind the binary when the CLI changes.

## Decision

- One verb table in [`verbs.rs`](../../crates/adlc-next/src/verbs.rs) lists every verb, flag and argument.
  `--help` and completion read it. Tests fail when the parser and the table disagree.
- `adlc-next completion zsh|bash|fish` prints a thin script. On Tab, the script runs the hidden verb
  `adlc-next __complete <words…>`. The binary prints the candidates.
- `__complete` reads the run state and the settings. It writes nothing, takes no lock and calls no network or model.
  It prints nothing when its answer is not ready within 50 ms, so a slow disk never blocks the shell.
- `__complete` is not an agent verb or a serve op. The shell guard denies it to an agent.
- `doctor` writes the script to the shell's standard per-user folder and rewrites it when it differs from the
  binary's script. It never edits a shell startup file. For zsh without a user folder on `fpath`, it prints the one
  line to add.
- The CLI keeps its hand-written parser. Its refusals and exit codes stay as [the contract](../contract.md) states.

## Consequences

- Completion always matches the installed binary, for any version.
- A new verb or flag needs a table entry in the same pull request, or a test fails.
- PowerShell and elvish have no script.

See [the contract](../contract.md#shell-completion) for the exact rules.
