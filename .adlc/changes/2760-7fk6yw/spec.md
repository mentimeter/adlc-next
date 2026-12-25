# Let a practice require new proof records for listed paths

## Intent

A practice of an external pack can list paths whose changes need new proof, and the core refuses a plan that only reuses old proof for them. See [issue #2760](https://github.com/mentimeter/adlc-next/issues/2760).

## Done when

1. A pack with a valid `plan.requireNew` list loads, and a wrong shape or an unknown key in the list or an entry refuses the pack.
2. A plan whose records only reuse proof for a listed changed or planned file is refused, and a `create` or `update` record passes. Excluded, deleted and unlisted files need no new proof.
3. A run whose plan reuses proof for a listed file is refused at the plan step with no owner question, and passes with new proof. The planner's notes name the rule.
4. A run that changes a listed committed file is refused with only a reuse record and passes with an update record. A deleted listed file needs none.

## Behavior choices

- Choose per list entry: its `per` key says `path` for a new or updated record for each matching file, or `practice` for one such record. (D2)
- A practice without a plan section, such as the reference Storybook practice, cannot use the list. Its measurement already fails on a missing story.
- The rule applies to normal and retroactive runs. The final gate does not check it again.

## Out of scope

- Adding the list to the reference Storybook practice or to `init`: neither has a practice with a plan section, so the list fits nowhere.
- A new pack schema version: older cores already refuse an unknown key in a plan section.

## Known gaps

None.

## Quality repairs

- A planning test row shows that a file outside the paths of the pack's config entry needs no new proof.
- The run test of outcome 3 checks that the planner's notes name the rule.

## Changed tests

- `crates/adlc-next/tests/it/signals.rs`: new run tests for planned and committed paths, plus the check that the planner's notes name the rule.
- `conformance/vectors/packs/external-packs.jsonl`: new rows for valid and refused lists; no existing row changes.
- `conformance/vectors/planning/practices.jsonl`: new rows for refused and passing plans, plus the row for a file outside the pack's config paths.

---

## Appendix

### Links

- Plan section parser: [`crates/adlc-packs/src/external.rs`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/crates/adlc-packs/src/external.rs#L888-L960)
- Plan check and brief: [`crates/adlc-core/src/practice_records.rs`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/crates/adlc-core/src/practice_records.rs#L730-L760)
- Vector test helper: [`crates/adlc-core/src/practice_records.rs`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/crates/adlc-core/src/practice_records.rs#L1133-L1165)
- Vector schema: [`crates/adlc-schema/src/lib.rs`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/crates/adlc-schema/src/lib.rs#L520-L530)
- Contract §4: [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/docs/contract.md?plain=1#L1140-L1172)
- Contract §11.2: [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/docs/contract.md?plain=1#L31228-L31240)
- Pack vectors: [`conformance/vectors/packs/external-packs.jsonl`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/conformance/vectors/packs/external-packs.jsonl#L131-L133)
- Planning vectors: [`conformance/vectors/planning/practices.jsonl`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/conformance/vectors/planning/practices.jsonl#L104-L106)
- Run tests: [`crates/adlc-next/tests/it/signals.rs`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/crates/adlc-next/tests/it/signals.rs#L3018-L3157)
- Storybook practice: [`packs/practices/storybook/pack.json`](https://github.com/mentimeter/adlc-next/blob/8cebb3143a1b2bda11114c2b212a363307378a09/packs/practices/storybook/pack.json#L8-L40)

### Changes

- `crates/adlc-packs/src/external.rs`: `Plan.require_new` with `RequireNew` and `RequirePer`; `parse_plan` reads `requireNew` through its own entry parser and refuses a bad shape, glob, key or `per`. Check 1
- `conformance/vectors/packs/external-packs.jsonl`: rows for valid and refused lists. Check 1
- `crates/adlc-core/src/practice_records.rs`: `Planned.config_paths`, `changed_paths` and `require_new_problems` in `plan_problems`; requirement lines in `brief_text`. Check 2
- `conformance/vectors/planning/practices.jsonl`: refused and passing rows with `changed` paths, plus the repair row for a file outside the pack's config paths. Check 2
- `crates/adlc-schema/src/lib.rs`: the optional `changed` list in the planning practice vector schema, plus an optional list of pack config paths for the repair row. Check 2
- The vector helper in the test module of `crates/adlc-core/src/practice_records.rs` reads the optional pack config paths instead of always `**`. Check 2
- `crates/adlc-next/tests/it/signals.rs`: run tests for planned and committed paths; the repair asserts that `practices-brief.md` in the run's state folder names the rule. Check 3, Check 4
- `docs/contract.md`: §4 refusal at the plan steps, and the §11.2 key and entry table. No check: documentation only.

### Implementation choices

- The checked paths are the spec's planned files plus the files changed since the run base, without deleted files, limited to the pack config entry's `paths`.
- New proof is the `target` or `path` of a `create` or `update` record. The check reads only paths and records, so a measurement judgment cannot drop a required record.
- `plan_problems` runs at `plan`, `questions` and `plan-approval`; the gate does not call it.
- `per: practice` reports one problem with the first matching file.

### Test plan

- Unchanged: `crates/adlc-conformance/tests/it/planning.rs`: its plan-problem test reads no `requireNew` list, so no new problem appears.
- Unchanged: the gate does not check the new rule.
  - `crates/adlc-gate/tests/it/main.rs`
  - `crates/adlc-gate/tests/it/practices.rs`

### Checks

Check 1: `cargo test --offline -p adlc-review --test it external_packs::external_pack_vectors_pass`
Check 2: `cargo test --offline -p adlc-core --lib practice_records::tests::practice_vectors_pass`
Check 3: `cargo test --offline -p adlc-next --test it signals::a_practice_with_a_plan_section_needs_records_for_the_paths_that_need_new_proof`
Check 4: `cargo test --offline -p adlc-next --test it signals::a_practice_with_a_plan_section_needs_records_for_committed_paths`
