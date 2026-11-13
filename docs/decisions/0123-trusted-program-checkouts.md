# Trusted programs outside enclosing checkouts

Issue #123. The rules are in [contract §7.3](../contract.md#73-modes-of-the-binary) and
[§12](../contract.md#12-settings-and-policy).

Exclude programs in every enclosing checkout, not only the nearest checkout. A nested clone, submodule or linked
worktree must not make a program planted in its outer clone or main worktree trusted. Check both the repository path
and the working folder, before and after resolving links. Compare paths without case on macOS and Windows.

Exclude PATH entries rather than refusing these layouts. The core makes worktrees for runs, and submodules are normal
repositories. A trusted executable elsewhere on PATH lets both work without trusting programs supplied by the change.
When no trusted executable remains, name the excluded folder and checkout so the next action is clear.

Read `.git` and `commondir` files rather than asking git for its folders: a trusted git is needed before git can be
asked. Follow those files to the worktree's git folder and shared folder, then inspect the shared folder's ancestors.
Fail closed on unreadable or malformed links and missing targets. Silently ignoring a broken link would trust programs
in a main checkout that the lookup failed to locate. Name repair or pruning as the next action.

Check the base object's type before reading config trees. A tree is not a commit even if `ls-tree` accepts it. Missing
base objects refuse `base-config-unreadable` with a fetch action; they never mean empty settings. Preserve git's first
stderr line, bounded to 300 characters. Lookup errors at start have their own `trusted-git` code and recovery action.

## Known limits

- From a linked worktree, a separate git folder (`--separate-git-dir` or `core.worktree`) has no file link back to the
  main checkout. Finding it needs repository config parsing or a disk scan. Refusing would also block worktrees of bare
  clones. A location-only test pins this limit and never runs the planted executable.
- Unrelated clones elsewhere on disk remain possible PATH folders. The lookup does not scan the disk for clones.
- Windows checks location only. Unix ownership and write-permission checks are unchanged.
- This is not a filesystem sandbox: concurrent replacement of checked paths still needs operating-system protection.
