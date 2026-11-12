# Four add-only signals

Status: Proposed. Issue #5. Owner approval is required before merge.

Keep detection in `adlc-signals`. Apply deterministic rules first. Use one typed `judge` call only
for undecided signals. An unavailable or uncertain judgment adds the signal. A judgment cannot
drop a rule's result. Keep the first source and reason for every signal.

Repository path settings only add sensitive and trust-root paths. Use both the base and working
settings so deleting a pattern cannot bypass it. Ignore only the run-data files defined in
[contract §5](../contract.md#5-signals), not agent instructions in run folders.

No signal takes the minimal path. Signals add only steps this binary has. Record each unavailable
step as `not-run`, with a reason, and ask the owner whether to continue. Never substitute a pass.

Issue #60 extends the built-in roots to agent instructions, commit hooks, Git and build config,
and setup scripts, as listed in [contract §5](../contract.md#5-signals). All built-in roots match
using case-insensitive matching by Unicode full case mapping (uppercase, then lowercase);
repository-configured paths stay case-sensitive. Nested copies count only where the listed pattern
allows them. Directory roots also match the bare directory. Mode changes at literal directory
prefixes count too; for `**/` roots, the last path component must be the leading literal directory.
The run-data exemption still applies first, except for agent instruction filenames;
deleted and renamed-away roots still count, and repository settings cannot remove built-in roots.
Request rules also test relative paths and Markdown links to repository files, including line
references and possessives. They do not parse URLs for repository paths below `/blob/<ref>/`.

The proposed contract text and its vectors ship together. The executable rules are
`conformance/vectors/signals/rules.jsonl` and `steps.jsonl` in that directory.
