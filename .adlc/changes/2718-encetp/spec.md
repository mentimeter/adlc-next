# Choose model families instead of copying model defaults

## Intent

`init` copies exact model ids into each repository, so they stop following new releases. The owner should choose model families (providers), and the core should pick the models. See [issue #2718](https://github.com/mentimeter/adlc-next/issues/2718).

## Done when

1. In a new repository, `init` writes no model settings, and roles use the built-in defaults. An existing `models` section stays unchanged.
2. `init` asks the agent for model families only when `models.families` is not set.
3. A valid agent answer gives one `models.families` proposal; applying it writes nothing else. A family with no reachable model is refused with a fix. A one-family proposal says that reviews share that family and a person decides approvals.
4. With one allowed family, every role resolves within it.
5. With two families, reviewers still move to the family that did not write the change.
6. A role pinned outside the allowed families is a config error that names the fix.
7. Each built-in strength resolves for each supported family.
8. `doctor` shows the allowed families and, with one family, the same effect on reviews and approvals.
9. `doctor` notes a section that equals an earlier built-in set, and does not note a changed section.
10. Help and shell completion show `--agent-models`.

## Behavior choices

- A section that sets only `families` keeps the built-in role choices. A section that sets roles or strengths still owns them.
- `init` refuses a families proposal that conflicts with a pinned role.

## Out of scope

- Model ids without a version.
- A models list from the Claude Code adapter.
- Comparing the defaults with provider catalogs.
- A test of the contract text: docs are not tested; the contract changes with the tests above.

## Changed tests

- `crates/adlc-next/tests/cli/init.rs`: no written `models` section; the vector test counts only repository check `agent:` lines.
- `crates/adlc-models/tests/it/config.rs`: `builtin_equals_default_models` with longer strength lists.

## Outside states

- Harness models list — has a model of each named family: one proposal. Test: `crates/adlc-next/tests/cli/init.rs`
- Harness models list — lacks a named family: that family is refused. Test: `crates/adlc-next/tests/cli/init.rs`
- Harness models list — empty: each family is refused. Test: `crates/adlc-next/tests/cli/init.rs`

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next`: out of scope, the repository home page.
- `https://claude.ai/code`: out of scope, the footer of the issue.
- `https://avatars.githubusercontent.com/u/1075799?v=4`: out of scope, the author's avatar.

- [`crates/adlc-models/src/defaults.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-models/src/defaults.rs#L3-L25): `DEFAULT_MODELS`; `cheap` lists only an OpenAI model and `frontier` only an Anthropic one.
- [`crates/adlc-models/src/config.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-models/src/config.rs#L79-L103): `from_config_json`; a present `models` section replaces every built-in role pin.
- [`crates/adlc-models/src/config.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-models/src/config.rs#L227-L229): `families()`, the families of the configured models.
- [`crates/adlc-models/src/resolve.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-models/src/resolve.rs#L20-L54): `resolve` takes `strengths[strength][0]`; the reviewer, approver and second-opinion rules also walk the strength lists.
- [`crates/adlc-core/src/init.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-core/src/init.rs#L825-L833): `init` adds the whole `DEFAULT_MODELS` block.
- [`crates/adlc-core/src/init.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-core/src/init.rs#L397-L404): `Proposing` holds `--agent-checks`.
- [`crates/adlc-core/src/init.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-core/src/init.rs#L841-L894): proposals are collected, applied and printed.
- [`crates/adlc-core/src/init/proposals.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-core/src/init/proposals.rs#L629-L700): `add_repository_checks` and `apply`.
- [`crates/adlc-core/src/repository_check_proposals.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-core/src/repository_check_proposals.rs#L495-L578): the `agent:` line and the refusal lines to follow.
- [`crates/adlc-core/src/doctor.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-core/src/doctor.rs#L2548-L2571): `model_checks` loads the config and prints `models: note:` lines.
- [`crates/adlc-next/src/cli.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-next/src/cli.rs#L1425-L1450): `init` flag parsing.
- [`crates/adlc-next/src/verbs.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-next/src/verbs.rs#L585-L600): the `init` row of the verb table.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/docs/contract.md?plain=1#L9895-L9907): §7.1, "Set up a repository".
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/docs/contract.md?plain=1#L29385-L29400): §11.1, "Agent proposals".
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/docs/contract.md?plain=1#L31500-L31506): §12, "`init`".
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/docs/contract.md?plain=1#L32959-L32988): §12, "Models".
- [`docs/configuration.md`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/docs/configuration.md?plain=1#L462-L490): model families and the `models` row.
- [`crates/adlc-next/tests/cli/init.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-next/tests/cli/init.rs#L1576-L1605): `initialized_models_equal_builtin_role_choices`.
- [`crates/adlc-next/tests/cli/init.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-next/tests/cli/init.rs#L2193-L2196): the vector test counts every `agent: ` line.
- [`crates/adlc-models/tests/it/config.rs`](https://github.com/mentimeter/adlc-next/blob/c73b2ae477984a64d7b7f8116440b15a26dd2340/crates/adlc-models/tests/it/config.rs#L285-L343): `invalid_models_name_the_file_and_fix`.

### Changes

- `crates/adlc-models/src/defaults.rs`: each strength lists one model per family that the defaults use (D2), after the current entries, so the first model of each strength stays the same. Add `EARLIER_DEFAULT_MODELS`, the earlier sets (D3). Check 7.
- `crates/adlc-models/src/config.rs`: accept `models.families`. After loading, drop built-in role pins outside it, filter strength lists and pinned fallbacks to it, and refuse a repository pin outside it. A section with `families` and no roles, strengths or effort keeps the built-in roles (D1). Add a reader for the allowed families. Checks 1, 4, 6.
- `crates/adlc-models/src/resolve.rs`: no change expected; the filtered lists keep the family rules. Checks 4, 5.
- `crates/adlc-core/src/init.rs`: stop adding `models`; print a line that the built-in models apply. Add `agent_models` to `Proposing`. Print one `agent: models` line when `models.families` is absent. Checks 1, 2.
- `crates/adlc-core/src/model_proposals.rs` (new): parse and check the `--agent-models` file, build the proposal line and the one-family effects text. Check 3.
- `crates/adlc-core/src/init/proposals.rs`: hold the families proposal; `apply` sets only `models.families`; refuse a conflict with a pinned role. Check 3.
- `crates/adlc-core/src/doctor.rs`: print the families line, the one-family line and the earlier-set note. Checks 8, 9.
- `crates/adlc-next/src/cli.rs`, `crates/adlc-next/src/verbs.rs`: the `--agent-models <file>` flag, its usage text and help. Check 10.
- `docs/contract.md`: §7.1 and §12 "`init`" stop listing `models`; §11.1 gains the models agent proposal; §12 "Models" drops "equal the settings that `init` writes" and describes `families`. No check: docs.
- `docs/configuration.md`: same rules for readers (added by the planning agent). No check: docs.

### Implementation choices

- Strength lists skip models outside `families`; a strength left with no model is a config error that names it. A section with `families` and no `roles`, `strengths` or `effort` keeps the built-in role pins (D1). Any other section owns its roles, as today, so existing configs resolve as before.
- New strength entries (D2), appended after the current ones: `cheap` gains `anthropic/claude-sonnet-5.5`, `google/gemini-4-argon` and `deepseek/deepseek-v4.1-flash-1214`; `mid` gains the last two; `frontier` gains `openai/gpt-6.2-sol` and the last two.
- `EARLIER_DEFAULT_MODELS` holds each distinct `DEFAULT_MODELS` value in the git history of `defaults.rs` (D3), including the value at the run base.
- Filter once at load, so `resolve`, the reviewer rule, the approver and second-opinion need no change.
- `families` is a nonempty list of nonempty strings without `/`; a duplicate is an error. A name matches the text before the first `/` of a model id. Virtual aliases under one prefix count as one family for the one-family notes; the family rules still treat each alias as its own family.
- The `agent: models` line asks for `available` from the harness models list or gateway, never from memory, and `families` from the owner when unknown.
- `--agent-models` refusals follow `repository_check_proposals.rs`: a bad file gives one `agent proposals: refused:` line; a bad family gives `agent proposal <index>: refused: <why> Fix: <next action>`, with the index into `families`. A strength with no model in both `families` and `available` refuses too.
- A proposal replaces an existing `families` list.
- The earlier-set note compares JSON values, not text.

### Test plan

- Test: `crates/adlc-next/tests/cli/init.rs`: `initialized_models_equal_builtin_role_choices` gets rows for a new repository and an existing section. New table tests `init_asks_the_agent_for_model_families` (with and without `families`) and `agent_model_proposals_are_checked_and_applied` (valid one and two families, a family with no model, a bad file, an empty `available`, a conflict with a pin).
- Test: `crates/adlc-models/tests/it/family.rs`: new table test `families_limit_role_models`: `["anthropic"]` and `["openai"]` with every role, `premortem` included. New table test `families_keep_the_reviewer_family_rule`: two families, with reviewers moved away from the family that wrote the change.
- Test: `crates/adlc-models/tests/it/config.rs`: rows in `invalid_models_name_the_file_and_fix` for a pinned role, a pinned fallback and an empty strength outside `families`; new test `each_builtin_strength_covers_each_supported_family`.
- Test: `crates/adlc-next/tests/cli/doctor.rs`: new tests `doctor_names_model_families` (unset, one, two families) and `doctor_notes_an_old_copy_of_the_model_defaults` (each earlier set; one changed value).
- Unchanged: these read `DEFAULT_MODELS` or write their own `models` sections, and the first model of each strength stays the same.
  - `crates/adlc-next/tests/it/full_lifecycle.rs`
  - `crates/adlc-models/tests/it/role.rs`
- Unchanged: these call `from_config_json` or `resolve` without `families`, so loading and resolution follow today's rules. The new strength entries come after the current ones, so a walk of a built-in list meets the same models first. Re-run them if a walk reaches past the current entries.
  - `crates/adlc-models/tests/it/second_opinion.rs`
  - `crates/adlc-review/tests/it/second_opinion.rs`
  - `crates/adlc-next/tests/it/second_opinion.rs`
  - `crates/adlc-conformance/tests/it/model_fallback.rs`
  - `crates/adlc-next/tests/it/review.rs`
  - `crates/adlc-next/tests/it/premortem.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next initialized_models_equal_builtin_role_choices`
Check 2: `cargo nextest run -p adlc-next init_asks_the_agent_for_model_families`
Check 3: `cargo nextest run -p adlc-next agent_model_proposals_are_checked_and_applied`
Check 4: `cargo nextest run -p adlc-models families_limit_role_models`
Check 5: `cargo nextest run -p adlc-models families_keep_the_reviewer_family_rule`
Check 6: `cargo nextest run -p adlc-models invalid_models_name_the_file_and_fix`
Check 7: `cargo nextest run -p adlc-models each_builtin_strength_covers_each_supported_family`
Check 8: `cargo nextest run -p adlc-next doctor_names_model_families`
Check 9: `cargo nextest run -p adlc-next doctor_notes_an_old_copy_of_the_model_defaults`
Check 10: `cargo nextest run -p adlc-next --bin adlc-next every_parser_flag_is_in_the_table_and_back`
