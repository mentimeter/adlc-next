# Four add-only signals

Status: Proposed. Issue #5. Owner approval is required before merge.

Keep detection in `adlc-signals`. Apply deterministic rules first. Use one typed `judge` call only
for undecided signals. An unavailable or uncertain judgment adds the signal. A judgment cannot
drop a rule's result. Keep the first source and reason for every signal.

Repository path settings only add sensitive and trust-root paths. Use both the base and working
settings so deleting a pattern cannot bypass it. Ignore `.adlc/changes/**`, which holds run data.

No signal takes the minimal path. Signals add only steps this binary has. Record each unavailable
step as `not-run`, with a reason, and ask the owner whether to continue. Never substitute a pass.

The proposed contract text and its vectors ship together. The executable rules are
`conformance/vectors/signals/rules.jsonl` and `steps.jsonl` in that directory.
