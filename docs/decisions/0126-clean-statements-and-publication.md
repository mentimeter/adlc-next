# Clean statements and publication

Issue #126. The rules are in [contract §7.3](../contract.md#73-modes-of-the-binary),
[§9.2](../contract.md#92-a-statement), [§9.3](../contract.md#93-signing) and
[§9.4](../contract.md#94-raw-evidence).

Blank every configured filter driver before reading checkout files. Attributes can name drivers in
`.git/info/attributes`, so ignoring committed attributes alone is not enough. Config names find drivers without
running their programs. Separate environment keys preserve dots and equals signs in driver names. A working-tree
reader reuses one trusted lookup and one filter scan for every command it makes. The scan itself uses trusted git
and runs no clone program. Object and ref reads run no filter programs and do not scan. Building their command
must not execute git: lookup-only checks must not run a program, and spawn errors belong at the caller's spawn.

Publication keeps credentials and transport settings from the person, but not programs configured by the clone.
A build runs project code which can write local config. Git records the scope, not who wrote it; refuse local and
worktree program keys even if the person set them. Give the person a global-config or removal action. Included
files inherit their config scope. URL rewrites remain useful and allowed because the transport allow-list still
refuses program transports. Disable client hooks, push signing and recursive submodule pushes separately.

Inspect initialized submodules with their own readers instead of asking git status to recurse. This applies the
same filter, ignore and flagged-path rules at each level without starting clone-configured programs. Refuse files
in uninitialized gitlink folders: git treats them as opaque, but they can affect a build. Cap recursion at eight
levels to bound work.

Share the flagged-path comparison between clean statements and signal diff. Compare type, mode and raw blob bytes,
never a hash that runs checkout conversions. Honor only the person's system/global line-ending preference.

Scrub URL users that look secret-shaped, fat-arrow values, unspaced equality values and simple typed assignments.
Keep comparisons followed by whitespace and annotations without assignment unchanged. Existing vectors remain
unchanged; new vectors assemble synthetic values at run time.

## Known limits

- System/global config and environment are the person's; this is not a sandbox.
- Clone-local program keys refuse even when the person set them. Git has no authorship record for config keys.
- Remote helpers outside `file:git:http:https:ssh` refuse.
- Flagged filtered files, including Git LFS, refuse. A stale stat cache reports filtered files as changed until the
  person's git refreshes the index.
- The person's `autocrlf` permits an LF-to-CRLF-only flagged difference even under `-text`.
- Unix filesystems without an execute bit make a flagged `100644` path refuse.
- Config changes between scan and command are not caught.
- Submodules nested beyond eight levels refuse.
- Scrub does not recognise call-wrapped values (`Some("…")`) or types containing quotes.
- Local evidence writes in `git.rs` and `sign.rs` (`update-ref`, `mktree`, `hash-object -w`, commit) still use git from
  PATH and clone hooks. Follow-up #134 covers these writes; signing must keep the person's normal setup.
