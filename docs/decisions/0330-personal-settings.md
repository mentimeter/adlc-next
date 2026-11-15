# Personal settings

Only expose choices the core reads: `pullRequest.hold` and `worktree.mode`. The latter defaults to `reuse`;
its behaviour belongs to #325. Do not show a menu of promises that have no reader.

The core owns definitions, values, labels and question arguments. The adapter forwards the core's flow and text.
The flow takes ideas from an earlier process tool, not its text. It asks for settings first, then values, and writes
only changed answers. The CLI also works without a run or a repository.

Precedence is organisation lock, personal choice, repository default, built-in default. Only `worktree.mode` has a
repository default. A policy path follows the gate's repository-relative path rules, but this loader reads the
working tree, not the trusted base. The lock advises. It is not a security boundary and the gate does not enforce
worktree mode. See [the settings contract](../contract.md#12-settings-and-policy).

Write with a same-folder temporary file, sync, then rename. Preserve existing permissions. Keep unknown keys and their
order with ordered key/raw-value lists for the top level and touched section. Do not enable JSON `preserve_order`:
that would also change packet bytes outside settings. A no-op must not rewrite the file.
