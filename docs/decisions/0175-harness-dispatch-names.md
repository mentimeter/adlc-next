# Harness-ready dispatch names

Issue #175. The rules are in [contract §7.2](../contract.md#72-for-the-agent),
[§8](../contract.md#8-the-adapter) and [§13](../contract.md#13-a-runs-state).

The dispatch packet must work as given. A gateway id is not always a harness model id, and a workflow role is not
always a harness agent. Asking the main agent to repair either name makes a valid packet depend on a guess.

The adapter owns the naming facts because providers and agents belong to the harness. It forwards those facts as
`harness` data, separate from capabilities. The core maps them in one place and keeps `gatewayModel` and `role`
alongside the harness-ready `model` and `agent`. The core holds no provider name.

Use a named role agent when reported; otherwise use the reported default and put the role in the brief. OpenCode's
adapter reports the `general` agent. It forwards the session provider, or the plugin's `modelProvider` option when
the session has none. It never invents a provider. Missing facts leave explicit `unmapped` actions, not a silent
gateway-id fallback. A new report on `next` repairs an open run without restarting its workflow.

The dispatch vectors cover both naming modes, a role agent, the default agent, absent reports, missing provider or
default agent, and no per-dispatch model support. Scripted adapter checks cover session and config providers.
Checking the harness's available-model list and repeating the live model-backed check are outside this change.
