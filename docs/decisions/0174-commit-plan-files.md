# Commit plan files during planning

Issue #174. The rules are in [contract §6](../contract.md#6-steps),
[§7.2](../contract.md#72-for-the-agent) and [§8](../contract.md#8-the-adapter).

The agent commits `.adlc/changes/<run>/` before leaving each planning step. The core never commits for it.
Keep `test-first` limited to test files. Deferring the plan commit until then makes the first checked statement
refuse files that the builder may not write or commit.

The core writes and seals run fields before checking that the run folder is clean. If that write dirties the folder,
`done` names the two scoped git commands and asks for `done` again, without advancing or counting a flail.
The second check writes identical bytes. Approval covers the plan, not HEAD or run fields, so it survives the commit.

Only plain `git add -- <paths>` and `git commit -m <message> -- <paths>` qualify in planning. Check their paths
against `mayWrite` and frozen paths from the repository root. Keep the general git parser unchanged.
Repository hooks can still run during a commit. These path rules are a guardrail, not a sandbox.

The Serve lifecycle runs each instructed planning command through `tool-before` before executing it. It never uses
a commit-everything helper for plan files. It checks stable ticket and signals bytes across retries, and a clean run
folder before `test-first` and `build`. Signal rules still exclude the defined run-data files under
`.adlc/changes/`. Raw pack and review diff readers include those files; this change leaves those readers unchanged.

## Addendum: one done at plan (#234, S1)

The core writes run fields only when a value differs. The brief's ticket shape holds the core's current run fields.
A planner that keeps them and adds no signal or question commits once and calls `done` once. Formatting alone never
triggers a rewrite. The seal covers the planner's bytes. The core still never commits.
