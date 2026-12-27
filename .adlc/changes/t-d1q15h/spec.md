# Point pull request bodies at the repository template

## Intent

Agents in this repository wrote pull request bodies without the repository template. [`AGENTS.md`](https://github.com/mentimeter/adlc-next/blob/67b02ffe2eb92048d49265446a9ac28d95a50ce2/AGENTS.md?plain=1#L24-L29) asked for the title format, but not for the body format. This change adds one rule to that file, so agents and contributors write each body with the [pull request template](https://github.com/mentimeter/adlc-next/blob/67b02ffe2eb92048d49265446a9ac28d95a50ce2/.github/pull_request_template.md?plain=1#L1-L32). It has no issue; the owner agreed it in the chat.

## Done when

1. The "How work is done" section of `AGENTS.md` tells agents to write the pull request body with the template and to fill every section. A body with every template heading passes ADLC's description check; a body without one is refused, as before.

## Behavior choices

- No new test: the change adds one line of instructions to a doc. No program reads that line, and tests do not check the words of a doc.
- Keeps: ADLC reads the same template and checks a description against its headings, as before.
- The rule lives in this repository's AGENTS.md. Other repositories do not change.
- Keep the template as it is. Its own hints still say when a section may be "N/A".
- Keep "Fill every section": agents keep every template heading and write N/A where nothing applies. They never omit a section.

## Out of scope

- The personal agent config outside this repository. The owner asked to leave it alone.
- Changes to `.github/pull_request_template.md`.
- The draft pull request [#2954](https://github.com/mentimeter/adlc-next/pull/2954) is already open on this branch. This run does not open another one.
- How ADLC builds and checks a run's description. It already reads the same template.

## Known gaps

None.

## Quality repairs

None.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/pull/2954`: read. The draft pull request of this branch.

### Changes

- [`AGENTS.md`](https://github.com/mentimeter/adlc-next/blob/67b02ffe2eb92048d49265446a9ac28d95a50ce2/AGENTS.md?plain=1#L24-L25): after "Keep a pull request to one change", one bullet links [`.github/pull_request_template.md`](https://github.com/mentimeter/adlc-next/blob/67b02ffe2eb92048d49265446a9ac28d95a50ce2/.github/pull_request_template.md?plain=1#L1-L32) and says to fill every section. Check 1.
- No change: [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/67b02ffe2eb92048d49265446a9ac28d95a50ce2/docs/contract.md?plain=1#L9500-L9509) already makes ADLC read the same template for a run's description. Check 1.

### Implementation choices

- The link is relative to the repository root, where `AGENTS.md` lives, so it opens on GitHub and in an editor.
- Check 1 does not check the words of the doc. It is the existing test for the template headings in a description: [`crates/adlc-next/tests/build/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/67b02ffe2eb92048d49265446a9ac28d95a50ce2/crates/adlc-next/tests/build/pull_request_step.rs#L1661-L1726).

### Checks

Check 1: `cargo nextest run -p adlc-next --test build the_description_follows_the_template_and_the_spec_of_the_run`
