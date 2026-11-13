# Path reviewers

**Proposed (#23).** Select `contract`, `spec-diff` and `accessibility` by deterministic path and size rules until
their signals exist. Rules add reviewers to an existing review step. They never add steps.

Keep the rules with the reviewer data. Choose once, before the first round, and save reasons in `review.json`.
Re-review only the reviewers that raised confirmed findings, on the fix's diff. This avoids widening later rounds.

Base settings remain authoritative. Union paths from the binary, base and working tree. Take the lower size limit
from base and working settings. A missing setting uses its built-in limit. Refuse unreadable or invalid base settings.
This prevents the change from removing its own review coverage.

Use 20 files and 3 top-level modules, with strict greater-than comparisons. Root files share one module.
Deleted and renamed-away paths count. Apply the run-data exemption from contract section 5. Built-in paths ignore ASCII case;
repository paths keep case. Test UI files also select accessibility.

Ship the accessibility pack as prose in system instructions. No automated checks, packet fields or pack tiers change.
The cost is up to three more provider calls in a first round. Existing family, verifier and stop rules still apply.

Run the reviewer-choice vectors through the `reviewer_choice_vectors_pass` library test. Keep the binary's
conformance area list unchanged for this change. A binary area can follow separately.
