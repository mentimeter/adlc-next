# Modular packs

The owner's decision for M1. The mechanisms are built in. The checks that teams choose are packs, as with ESLint
plugins.

## Built in for every repository

The steps, frozen tests, signed statements, the gate, trust roots, `REVIEW.md` in any directory with nesting, and
ignores that need a reason. A repository cannot turn these off.

A small core of lint rules is always on: secrets, blanket disable comments, and ignores without a reason. These rules
protect the tool's own guarantees, so a repository cannot drop them silently.

## Packs that teams choose

Everything else is a pack that a repository turns on: the other adlc-lint rules, Storybook and similar checks. A
repository can also turn off one rule of a pack.

No accessibility pack is planned. The accessibility reviewer and its prose from #23 stay as they are.

- **Default:** `adlc-next init` writes a recommended set of packs into `.adlc/config.json`. It is visible, and anyone
  can remove it. A repository with no pack config gets the same recommended set, so a new repository is not left
  without checks.
- **Organisation floor:** the organisation policy can lock a pack on. Teams add to it, but cannot remove a locked pack.
- **Nesting adds only:** a directory's config can turn on more packs for its files. Only the repository root or the
  organisation can turn one off.
- **Frozen for a run:** pack choices come from the base branch and freeze for the run, so a change cannot switch off
  the checks that judge it.
- **Recorded:** the certificate names every active pack and its digest, so a pass in one repository can be compared
  with a pass in another.

## Where packs come from

Built-in packs and packs local to the repository, in M1. Downloaded add-on packs need versioning, digests and a trust
model, so they get their own design later.

Packs that hold only data (rules and prose) are safe to load. A pack that runs a command, such as a Storybook or
visual check, can come only from the built-in packs or the repository's own config.
