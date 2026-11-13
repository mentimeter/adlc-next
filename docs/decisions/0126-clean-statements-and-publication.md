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
Working-tree readers, publication and local destinations also disable config-defined hooks (`hook.<name>`).

Publication keeps credentials and transport settings from the person, but not programs configured by the clone.
A build runs project code which can write local config. Git records the scope, not who wrote it; refuse local and
worktree program keys even if the person set them. Give the person a global-config or removal action. Included
files inherit their config scope. URL rewrites remain useful and allowed because the transport allow-list still
refuses program transports. Disable client hooks, push signing and recursive submodule pushes separately.
Local transports drop git's inherited config pins. Invoke the trusted executable's receive-pack and upload-pack
with their own hook, alternate-ref and receive pins. Refuse mixed local/network push URL lists before contacting
any destination. Clone-local TLS and proxy keys also refuse: they can expose the person's credentials without
running a program. Extra headers remain allowed for CI checkouts. Reuse one lookup and key scan per publication.

Inspect initialized submodules with their own readers instead of asking git status to recurse. This applies the
same filter, ignore and flagged-path rules at each level without starting clone-configured programs. Refuse files
in uninitialized gitlink folders: git treats them as opaque, but they can affect a build. Cap recursion at eight
levels to bound work.

Share the flagged-path comparison between clean statements and signal diff. Compare type, mode and raw blob bytes,
never a hash that runs checkout conversions. Honor only the person's system/global line-ending preference.
Compare an initialized gitlink's HEAD with its indexed commit. Dismiss line-ending changes only for regular files.
Pin stat settings on clean-check reads, and Unix mode/link settings. Refuse top-level worktree redirects except
submodule git directories; recursive checks must resolve back to the indexed submodule folder. Keep index path
bytes on Unix. Missing flagged entries pass only for skip-worktree with sparse checkout enabled.

Scrub URL users that look secret-shaped, fat-arrow values, unspaced equality values and simple typed assignments.
Keep comparisons followed by whitespace and annotations without assignment unchanged. Existing vectors remain
unchanged; new vectors assemble synthetic values at run time.
Colon-less URL users need at least 16 characters. Assignment separators include `:=`, `?=` and `+=`; unquoted
values stop before a closing parenthesis. Typed assignment detection requires whitespace around `=` or a quote
directly after it; a failed typed value match falls back to the ordinary field rule so padding cannot hide a value.

## Known limits

- System/global config and environment are the person's; this is not a sandbox.
- Clone-local program keys refuse even when the person set them. Git has no authorship record for config keys.
- Remote helpers outside `file:git:http:https:ssh` refuse.
- An atomic push is atomic per destination. A server that rejects refs outside its ref transaction, such as
  `receive.hideRefs` or `transfer.hideRefs` covering `refs/adlc/`, can accept the others. The core cannot detect hidden
  refs before pushing.
- A remote with several push URLs is pushed one URL after another. A later rejection does not undo earlier pushes.
- Flagged filtered files, including Git LFS, refuse. A stale stat cache reports filtered files as changed until the
  person's git refreshes the index.
- The person's `autocrlf` permits an LF-to-CRLF-only flagged difference even under `-text`.
- Unix filesystems without an execute bit make a flagged `100644` path refuse.
- Config changes between scan and command are not caught.
- Submodules nested beyond eight levels refuse.
- Review snapshots (`adlc-review`) and change packs (`adlc-packs`) still read checkout files with PATH git and
  clone config. Discovery in `adlc-core/src/git.rs` also uses PATH git and follows `core.worktree`. The clean check
  refuses a redirect itself, but starting at the top of a submodule checkout trusts its `core.worktree`. Follow-up #137.
- Windows git's stat cache has no change time, so same-size edits with restored mtime are not seen. With no execute
  bit or link type to check, `core.fileMode` and `core.symlinks` remain as the clone sets them.
- Some Unix git builds compare change time only to whole seconds; a same-size edit with restored mtime within
  that second can escape the stat cache too.
- Absent skip-worktree entries pass with clone-controlled `core.sparseCheckout`; the committed tree holds the file.
- Publication PATH drops untrusted-permission folders. Bare-name credential helpers in group-writable folders,
  such as a group-writable `/usr/local/bin`, need absolute-path configuration instead.
- Scrub does not recognise call-wrapped values (`Some("…")`) or types containing quotes.
- Scrub misses unspaced typed assignments such as `password:string=value`; type recognition needs language knowledge.
- Local evidence writes in `git.rs` and `sign.rs` (`update-ref`, `mktree`, `hash-object -w`, commit) still use git from
  PATH and clone hooks. Follow-up #134 covers these writes; signing must keep the person's normal setup.
