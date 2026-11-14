# M1: early adopters

Decisions for M1, when the first people outside the core team use `/adlc-next`. They apply once M0.1 is done.

- **The repository stays private for now.** npm provenance and the free Linux arm64 runners wait until it is public. Before it goes public, a full audit of the history for internal names and anything that looks like a credential comes first, because the history goes public too.
- **How users install it is decided later.** Early adopters build from source or use the release binaries. Package names under a scope are permanent once used, so they are chosen only when publishing is decided.
- **The owner approves every release.** Releases go through a `release` environment with the owner as the required reviewer, and only admins can push `v*` tags. When the owner is away, nothing ships.
- **Touch-per-signature keys are recommended, not required.** An agent that gets around the core can sign with the person's normal git key, because nothing asks the person each time. A key that needs a touch or Touch ID for each signature stops that. The docs and `doctor` recommend one. The gap stays a known limit, because the gate cannot check how a key is protected, and requiring one would mean a touch for every statement in a run.
- **An OS sandbox is spiked during M1.** Path rules are a guardrail, not a sandbox. The spike tests the native sandbox on each platform against real builds, then a design point decides whether runs use it.
- **OpenCode and OpenChamber only, for now.** M1 focuses on OpenCode and on OpenChamber, the main way people use it. Adapters for Claude Code and Cursor are deferred to a later milestone; they will pass the same conformance suite as OpenCode.
