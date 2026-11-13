# Trusted programs outside enclosing checkouts

Issue #123. The rules are in [contract §7.3](../contract.md#73-modes-of-the-binary) and
[§12](../contract.md#12-settings-and-policy).

Exclude programs in every enclosing checkout, not only the nearest checkout. A nested clone, submodule or linked
worktree must not make a program planted in its outer clone or main worktree trusted. Check both the repository path
and the working folder. A PATH folder counts as inside a checkout when any of its ancestors, after resolving links,
is inside one. Check the resolved executable again after resolving links. Compare paths without case on macOS and Windows.

Exclude PATH entries rather than refusing these layouts. The core makes worktrees for runs, and submodules are normal
repositories. A trusted executable elsewhere on PATH lets both work without trusting programs supplied by the change.
When no trusted executable remains, name the excluded folder and checkout so the next action is clear.

Read files rather than asking git for its folders: a trusted git is needed before git can be asked.
For each enclosing `.git` file, the lookup reads its `gitdir:` target. For a `.git` folder or link, the folder itself
is the git folder. In both cases it reads the git folder's optional `commondir` file, without running git.
For a real `.git` folder, not a link, a missing or permission-denied `commondir` read or folder canonicalisation
means no `commondir`; the folder remains excluded. This avoids refusing an enclosing checkout that the user cannot
search. Files and links still fail closed.
Follow these links to the shared folder, then inspect the shared folder's ancestors.
Fail closed on unreadable or malformed links and missing targets. Silently ignoring a broken link would trust programs
in a main checkout that the lookup failed to locate. Name worktree repair, submodule update or stale-entry removal for
a broken git link, and worktree repair or pruning for a broken shared-folder link.

Check the base object's type before reading config trees. A tree is not a commit even if `ls-tree` accepts it. Missing
base objects at start and done refuse `base-config-unreadable` with a fetch action; they never mean empty settings.
Another object type can only come from a changed saved base; refuse `signals-diff` and name starting a new run.
Preserve git's first non-empty stderr line, without control characters, bounded to 300 characters.
When `start` or `done` reads the run base or its config, lookup failures refuse `trusted-git`, preserving the lookup's
message and next action. Lookup failures inside the diff reader refuse `signals-diff`.

## Known limits

- With `--separate-git-dir`, nothing on disk points back to the main checkout; git itself lists the git folder as the
  main worktree. With `core.worktree`, the link back is in repository config, which the lookup does not parse because
  of `include` and `includeIf`. Telling bare clones apart (`core.bare`) would need the same config parsing.
  A location-only test pins the separate-git-dir limit and never runs the planted executable.
- Other linked worktrees of the same repository (`<shared>/worktrees/*/gitdir`) are not excluded; like unrelated clones,
  they do not enclose the repository or the working folder. A location-only test pins this limit.
- A git-new-workdir checkout has a `.git` folder whose objects, refs and config are symlinks, without `commondir`.
  The lookup does not find its main checkout. A Unix location-only test pins this limit.
  A follow-up issue tracks sibling worktrees and git-new-workdir.
- A checkout enclosing the repository also excludes every tool under it. Examples are a dotfiles clone at the home
  folder (`~/.local/bin`, `~/.cargo/bin`, `~/.nix-profile/bin`) or a Homebrew tap under `/opt/homebrew`.
  This fails closed; the refusal names the folder and checkout.
- Unrelated clones elsewhere on disk remain possible PATH folders. The lookup does not scan the disk for clones.
- Windows checks location only. Unix ownership and write-permission checks are unchanged.
- This is not a filesystem sandbox: concurrent replacement of checked paths still needs operating-system protection.
