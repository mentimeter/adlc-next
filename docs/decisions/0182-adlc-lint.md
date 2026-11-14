# Lint rules inside the core

Issue #182, tracking #178; also settles #72. The rules are in
[contract §11.3](../contract.md#113-lint-rules).

Security lint must not depend on a second executable from PATH or the working clone. The core already owns the
changed-line reader and embedded grammars, so it runs data-only rules in process. Language-specific rules live in
the packs. Shared text rules run even on files no language pack owns.

Keep the existing static-check ids and replacement mechanism. A replacement skips the pack's lint data, not the
shared rules. Record it as before. Keep the `command` label for callers that inspect check plans, but never execute
a lint check's label.

Errors block; advice does not. Changed lines bound the check without hiding the surrounding syntax. A local ignore
must name a rule and explain why it does not apply. Other tools' comments cannot turn these checks off. Blanket
disables are errors; named exceptions are listed for review.

Reviewers must see the exceptions independently of the step's mutable diagnostics. Recompute the listing from the
reviewed tree, scrub reasons, and cap each list with an omitted count. Omit an empty `lint` field so existing packet
bytes and hashes do not change. The run folder's `lint.json` is only a diagnostic, never evidence input.

Rule vectors moved to conformance without changing their expected findings. Scratch-repository scenarios cover
replacement boundaries, unowned files, changed lines and planted reports. Syntactic flow is limited; cross-file
reasoning and unsound guards still need review. The lint guide records those limits.
