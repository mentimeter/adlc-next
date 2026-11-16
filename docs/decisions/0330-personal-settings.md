# Personal settings

Only expose choices the core reads: `pullRequest.hold` and `worktree.mode`. The latter defaults to `reuse`;
its behaviour belongs to #325. Do not show a menu of promises that have no reader.

The core owns definitions, values, labels and question arguments. The adapter forwards the core's flow and text.
The flow takes ideas from an earlier process tool, not its text. It asks for settings first, then values, and writes
each chosen answer using the option's exact `apply.command`, whose binary is the absolute path of the running core.
The CLI also works without a run or a repository. The CLI and guard share the case-insensitive value-or-label matcher;
multiword labels require shell quotes. A bare binary name, wrapper, assignment or chain gets no special allowance.
Child sessions cannot change settings. `worktree.mode` can change during a run, but `pullRequest.hold` cannot change
while the session or any ancestor holds an open run. The refusal names a terminal command or waiting until no run is open.

Precedence is organisation lock, personal choice, repository default, built-in default. Only `worktree.mode` has a
repository default. A policy path follows the gate's repository-relative path rules, but this loader reads the
working tree, not the trusted base. The lock advises. It is not a security boundary and the gate does not enforce
worktree mode. These sources and locks apply only to settings output and write refusals. They never change a run:
engine, signals and the pull-request step load and validate only the personal file. A missing policy names creating
the file or removing `policy`; policy files cannot be symlinks or resolve outside the repository.
Locked settings are not offered as questions. See [the settings contract](../contract.md#12-settings-and-policy).

Write with a same-folder temporary file, sync, then rename. Preserve existing permissions. Keep unknown keys and their
order with ordered key/raw-value lists for the top level and touched section. Do not enable JSON `preserve_order`:
that would also change packet bytes outside settings. Reject duplicate keys rather than choosing one silently.
Untouched member values keep their bytes; the touched section may be reformatted. Do not change the writer for CRLF.
A no-op means the personal file already holds the choice, not that an effective default matches it.
Follow personal-file symlinks to existing regular files and write the resolved target in its folder; refuse dangling
and non-file targets. Sync the containing folder best effort on Unix after rename, and remove temporary files on failure.
Concurrent edits are best effort (last writer wins); the pre-rename content check catches some, not all, races.
