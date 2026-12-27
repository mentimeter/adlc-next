# Apply pull request title rules from the draft pull request

## Intent

The owner's personal pull request title rule reaches only the final review phase. So the draft pull request opens with a plain title, and the run changes it at the end. The planning agent writes the title that the draft uses. It must get the title rules too, so the draft title already follows them.

## Done when

1. At planning, the planning agent's brief names the repository's title rule and the owner's personal title rule for the pull request title, and says the repository rule wins.
2. The default or an empty personal title rule leaves the planning agent's brief unchanged, and a long rule keeps the brief within its word limit.
3. The building agent's brief still carries no title rule, so commit subjects keep the `type(scope): summary` form.
4. An eval run still ignores the owner's personal title rule.
5. The draft pull request still takes the pull request title that the plan wrote, then the plan title.

## Behavior choices

- Every planning agent dispatch gets the title rule line, at planning and at the questions phase. Both can rewrite the pull request title.
- The final review phase keeps its title rule lines. It keeps a title that already follows them.

## Out of scope

- Runs without a planning phase. Their draft title comes from the issue or the request, with no title rule.
- A title rule check. The repository's title pattern stays the only rule that ADLC enforces.
- An emoji that matches between the title and the commits. The planning agent and the building agent pick theirs apart.
- A guarantee that the draft title follows the rule. The planning agent fills it best effort, and the final review phase still fixes a miss.

## Changed tests

- `crates/adlc-next/tests/planning/planning.rs`: the test that says the title rule never changes the planning brief now expects the rule line. It drops the rule from its list of no-change settings and loses `the_title_rule_never_does` from its name.

---

## Appendix

### Links

- `https://github.com/mentimeter/adlc-next/pull/2940`: read. The final title gained the 🧪 emoji at the end of the run. The draft title had none.

### Changes

- [`crates/adlc/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/engine/packet.rs#L712-L741): the `Some("planner")` arm of `team_rules` appends a pull request title rule line when the run is not an eval run. It names the repository rule and the owner's rule, and says they apply to `pullRequestTitle` only. The comment at L714 changes to match. Check 1, Check 2, Check 4.
- [`crates/adlc/src/pull_request_step.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/pull_request_step.rs#L37-L82): a small helper builds the planner line from the run base config ([`guide::title_rule`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/pull_request_step/guide.rs#L218-L225)) and [`settings::title_rule_sentence`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/settings.rs#L455-L469). The `tail` lines stay as they are. Check 1.
- [`crates/adlc-next/tests/planning/planning.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc-next/tests/planning/planning.rs#L4240-L4301): one new table-driven test for the planner line, and the changed test above. Check 1, Check 2.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/docs/contract.md?plain=1#L9802-L9817): the title section says the planner brief carries the title rules for `pullRequestTitle`, and only the builder brief stays without them. The early draft part at [L9359-L9367](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/docs/contract.md?plain=1#L9359-L9367) says the plan title already follows the rules. No check: docs.
- [`docs/configuration.md`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/docs/configuration.md?plain=1#L655): the personal `pullRequest.titleRule` row says the draft title follows it too. No check: docs.

### Implementation choices

- The line goes in the brief's rules part, which is never cut; the request text makes room. Without a placeholder in the rule, the line has no placeholder legend.
- The ticket shape placeholder in [`signals.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/signals.rs#L2395) stays as it is.
- [`early_draft.rs`](https://github.com/mentimeter/adlc-next/blob/39f53b04d9d9fe926c76e043dc71a306fd628d1b/crates/adlc/src/pull_request_step/early_draft.rs#L337-L399) does not change: it already prefers `pullRequestTitle`.

### Test plan

- Test: `crates/adlc-next/tests/planning/planning.rs`. A new test `planner_brief_carries_the_pull_request_title_rules` has rows: owner rule only, repository rule only, both, and a rule with placeholders. Each row expects the rule text in the plan brief, and the repository rule first when both exist.
- Unchanged: the behavior that these tests pin stays.
  - `crates/adlc-next/tests/lifecycle/lifecycle.rs`
  - `crates/adlc-next/tests/planning/eval.rs`
  - `crates/adlc/src/pull_request_step/early_draft.rs`
- Unchanged: the final review phase's title rule lines and guide stay as they are.
  - `crates/adlc-next/tests/build/pull_request_step.rs`
  - `crates/adlc-next/tests/build/main.rs`
  - `crates/adlc-next/tests/planning/plan_review.rs`
  - `crates/adlc/src/pull_request_step/test_proof/tests.rs`
- Unchanged: they use default settings, so the planning brief gets no new line.
  - `crates/adlc-next/tests/lifecycle/team_rules.rs`
  - `crates/adlc-next/tests/lifecycle/main.rs`
  - `crates/adlc-next/tests/support/model.rs`
- Unchanged: they read the config or review packets, which this change does not touch.
  - `crates/adlc-paths/tests/it/config.rs`
  - `crates/adlc-gate/tests/it/gate.rs`
  - `crates/adlc-next/tests/dashboard/learn_propose.rs`
  - `crates/adlc-next/tests/review/review.rs`
  - `crates/adlc-packs/tests/it/steps.rs`
  - `crates/adlc-packs/tests/support/team_lint_step.rs`
  - `crates/adlc-review/tests/it/binary_files.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
  - `crates/adlc-review/tests/it/main.rs`
  - `crates/adlc-review/tests/it/round.rs`
  - `crates/adlc-review/tests/it/scrub.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`
  - `crates/adlc-review/tests/support/lint_packet.rs`
- CI runs `cargo fmt` and `cargo clippy -- -D warnings`.

### Checks

Check 1: `cargo nextest run -p adlc-next --test planning planning::planner_brief_carries_the_pull_request_title_rules`
Check 2: `cargo nextest run -p adlc-next --test planning planning::personal_question_levels_change_only_the_planner_brief`
Check 3: `cargo nextest run -p adlc-next --test lifecycle lifecycle::personal_title_rule_never_reaches_the_builder_dispatch`
Check 4: `cargo nextest run -p adlc-next --test planning eval::eval_start_ignores_personal_titles_and_planning_preferences`
Check 5: `cargo nextest run -p adlc the_early_draft_takes_the_pull_request_title_of_the_plan_then_the_plan_title`
