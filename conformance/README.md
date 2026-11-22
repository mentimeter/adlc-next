# Conformance suite

The executable form of [`docs/contract.md`](../docs/contract.md): data that states what the `adlc-next` binary must do,
and a runner, [`crates/adlc-conformance`](../crates/adlc-conformance), that checks the binary against it. The suite is
written before the core, so a core change can be checked against it from the first line of code.

| Folder | What it holds |
|---|---|
| [`vectors/lint/`](vectors/lint) | Pack and common lint rules, changed lines and reasoned ignores (contract 11.3, issue #182); executed by the `adlc-lint` engine test binary |
| [`vectors/review/reviewers.jsonl`](vectors/review/reviewers.jsonl) | Path and size reviewer choice, base settings and validation (contract 5 and 12, issue #23); checked by the `reviewer_choice_vectors_pass` library test |
| [`adlc-review/tests/round.rs`](../crates/adlc-review/tests/round.rs), [`harness.rs`](../crates/adlc-review/tests/harness.rs) | `rereview_packet_names_frozen_tests_the_fix_did_not_touch` and `keyless_rereview_packet_names_frozen_tests_and_refuses_findings_on_them` check read-only earlier context without widening finding scope (contract 6, issue #278) |
| [`adlc-core/src/planning.rs`](../crates/adlc-core/src/planning.rs), [`adlc-ticket/tests/spec.rs`](../crates/adlc-ticket/tests/spec.rs), [`adlc-review/tests/harness.rs`](../crates/adlc-review/tests/harness.rs), [`adlc-core/tests/review.rs`](../crates/adlc-core/tests/review.rs), [`adlc-core/tests/review_statements.rs`](../crates/adlc-core/tests/review_statements.rs) | Planner briefs list behavior-preserving edits; approved changes select tests even without a test signal; review fixes re-run tests with conservative moved-test candidates, including owner-granted rounds and retries; frozen paths stay protected; the builtin review gate refuses unreadable plans or approval chains (contract 4 and 6, issue #478) |
| [`adlc-review/tests/round.rs`](../crates/adlc-review/tests/round.rs), [`harness.rs`](../crates/adlc-review/tests/harness.rs) | `rereview_packet_holds_earlier_diff_of_a_file_the_fix_changes_again`, `rereview_gives_the_fixed_file_diff_before_frozen_diffs` and `keyless_rereview_shows_earlier_lines_of_a_fixed_file_and_refuses_findings_on_them` check earlier diffs of fixed files, their budget priority and unchanged finding scope (contract 6, issue #289) |
| [`adlc-review/tests/round.rs`](../crates/adlc-review/tests/round.rs), [`harness.rs`](../crates/adlc-review/tests/harness.rs) | `rereview_near_packet_cap_drops_frozen_diff_not_the_review`, `rereview_path_only_context_stops_at_packet_cap`, `rereview_diff_budget_counts_json_escapes` and `rereview_frozen_diffs_are_scrubbed_and_bounded` check context budgets and redaction; `round_one_requests_keep_the_original_system_prompt` and `keyless_review_dispatches_each_reviewer_and_passes` pin round-1 prompt bytes (contract 6, issue #278) |
| [`adlc-core/tests/review.rs`](../crates/adlc-core/tests/review.rs), [`second_opinion.rs`](../crates/adlc-core/tests/second_opinion.rs), [`adlc-review/tests/round.rs`](../crates/adlc-review/tests/round.rs), [`adlc-review/tests/second_opinion.rs`](../crates/adlc-review/tests/second_opinion.rs) | The rounds-limit handover offers `another round` and `stop`; a granted round re-reviews only the last fix and a clean round passes; one answer grants one round; a dismissed high finding offers only `stop` (contract 6, issue #303) |
| [`vectors/signals/`](vectors/signals) | Four add-only signals and their steps (contract 5 and 6, issue #5) |
| [`vectors/signals/steps.jsonl`](vectors/signals/steps.jsonl) | Optional pull-request tail order and silent absence (contract 6, issue #15) |
| [`vectors/existing-work/`](vectors/existing-work) | Entry, owner, intent and base-proof decisions; schema checks here, pure runners in core and packs (contract 6 and 7.2, issue #324) |
| [`vectors/planning/`](vectors/planning) | Run-folder checks, validation retry guidance and start ignore repair; executed against real Git and Serve by [`run_hygiene_vectors.rs`](../crates/adlc-core/tests/run_hygiene_vectors.rs), [`plan_hygiene_stages.rs`](../crates/adlc-core/tests/plan_hygiene_stages.rs), [`plan_hygiene_team.rs`](../crates/adlc-core/tests/plan_hygiene_team.rs) and [`plan_hygiene_frozen.rs`](../crates/adlc-core/tests/plan_hygiene_frozen.rs) (contract 7.2, issue #504) |
| [`vectors/existing-work/entry.jsonl`](vectors/existing-work/entry.jsonl) | Local entry facts and ordered refusals (contract 7.2, issue #324) |
| [`vectors/existing-work/entry.jsonl`](vectors/existing-work/entry.jsonl) | Default-branch refusal follows base and no-work checks; zero commits or no patch means `no-existing-work`. An unborn HEAD means no existing work, even without origin HEAD. Only setup changes ahead means `no-existing-work` (contract 7.2, issue #324) |
| [`vectors/existing-work/owner.jsonl`](vectors/existing-work/owner.jsonl) | Synthetic host replies, latest reviews of the head and runner reasons (contract 7.2, issue #324) |
| [`vectors/existing-work/intent.jsonl`](vectors/existing-work/intent.jsonl) | Cleaned distinct words and the five-word intent threshold (contract 7.2, issue #324) |
| [`vectors/existing-work/base-proof.jsonl`](vectors/existing-work/base-proof.jsonl) | Base, base-plus-tests and optional request-intent head comparisons, including `base-proof-red-at-head`, `base-proof-passes-at-head`, timeout and signal (contract 6, issue #324) |
| [`vectors/path-rules/`](vectors/path-rules) | Globs of `mayWrite` and frozen paths, and `tool-before` decisions (contract 8, issue #3) |
| [`vectors/mutator/`](vectors/mutator) | The `substitute` rule format, and runs on the Rust test repository (contract 11.1 and 6, issue #8) |
| [`vectors/mutator/rust-test-repo.jsonl`](vectors/mutator/rust-test-repo.jsonl) | A type-error mutant is `unviable`, not killed; `unviableMin` is a lower bound on that separate outcome (contract 6 and 11.1, issue #78) |
| [`vectors/mutator/typescript-test-repo.jsonl`](vectors/mutator/typescript-test-repo.jsonl) | Hollow and strong mutation runs, changed lines and comment-only changes (contract 11.1 and 6, issue #22) |
| [`vectors/adapter/`](vectors/adapter) | `serve` exchanges, and the shim with no binary (contract 7.3 and 8, issue #13) |
| [`adlc-core/tests/opencode_adapter.rs`](../crates/adlc-core/tests/opencode_adapter.rs) | Late `done` and wake replies, late budget validation, and outage session ancestry across branches (contract 7.3 and 8, issue #510) |
| [`adlc-core/src/ignore_baseline.rs`](../crates/adlc-core/src/ignore_baseline.rs), [`adlc-evidence/src/git.rs`](../crates/adlc-evidence/src/git.rs) | Baseline path decoding refuses lossy names, and streamed hashes match the existing digest (contract 9.2, issue #509) |
| [`vectors/adapter/serve.jsonl`](vectors/adapter/serve.jsonl), [`vectors/path-rules/tool-before.jsonl`](vectors/path-rules/tool-before.jsonl), [`adlc-core/tests/stop.rs`](../crates/adlc-core/tests/stop.rs) | Person-only stopping, guard release, retained guards from other runs, cancellation, locking and stopped-run lifecycle (contract 7.1, 7.2, 8 and 13, issue #240) |
| [`vectors/adapter/dispatch.jsonl`](vectors/adapter/dispatch.jsonl) | Harness-ready model and agent names, role prompts, and explicit unmapped actions (contract 7.2 and 8, issue #175); checked by the core's `dispatch_vectors_pass` and `dispatch_vectors_pass_over_serve` tests |
| [`vectors/signing/`](vectors/signing) | Host verification, allowed domains, and person approval (contract 9.3 and 12, issue #11) |
| [`vectors/signing/local-signature.jsonl`](vectors/signing/local-signature.jsonl) | Local approval signature shape, not signature verification (contract 9.3, issue #49) |
| [`vectors/evidence/statements.jsonl`](vectors/evidence/statements.jsonl) | Statement shape, exact bytes, subject binding, chain links and replaced static-check evidence names; `usageFixture` checks usage against a local evidence ref (contract 9.2, issues #38, #71 and #598) |
| [`adlc-core/tests/existing_work_vectors.rs`](../crates/adlc-core/tests/existing_work_vectors.rs), [`existing_work.rs`](../crates/adlc-core/tests/existing_work.rs) | Pure entry, owner and intent vectors; setup-only branches ([`existing_work_setup.rs`](../crates/adlc-core/tests/existing_work_setup.rs)); no-request start, one-time host read, intent question, history boundaries and required person approval (contract 3 and 7.2, issue #324) |
| [`adlc-core/tests/existing_work_text.rs`](../crates/adlc-core/tests/existing_work_text.rs), [`existing_work_regressions.rs`](../crates/adlc-core/tests/existing_work_regressions.rs) | Request intent, request.txt dispatch separate from author-only intent.txt, bounded briefs that name the request file without copying it, unborn-HEAD normal fallback, default-branch order, approval binding, hollow-extra-test refusal, failing extra tests through build, and optional `runC` evidence (contract 3, 4, 6 and 7.2, issue #324) |
| [`adlc-core/tests/existing_work.rs`](../crates/adlc-core/tests/existing_work.rs), [`adlc-ticket/tests/spec.rs`](../crates/adlc-ticket/tests/spec.rs) | Known gaps in planner instructions and chat approval; required for existing work, `None.` accepted, refused in normal runs or out of order, with repair text (contract 4 and 7.2, issue #324) |
| [`adlc-ticket/tests/approval.rs`](../crates/adlc-ticket/tests/approval.rs), [`existing_work.rs`](../crates/adlc-ticket/tests/existing_work.rs), [`adlc-gate/tests/existing_work.rs`](../crates/adlc-gate/tests/existing_work.rs) | Known gaps covered by approval and shown in changed-text requests; Appendix edits and absent-section digest compatibility; request intent schema and approval binding; `status_comment_says_intent_from_the_request` pins the gate line (contract 3, 4 and 10, issue #324) |
| [`adlc-signals/tests/existing_work.rs`](../crates/adlc-signals/tests/existing_work.rs), [`adlc-review/tests/reviewer_fallback.rs`](../crates/adlc-review/tests/reviewer_fallback.rs) | Existing-work signal parsing and spec-diff selection without adding that reviewer to normal fallback runs (contract 5, issue #324) |
| [`adlc-ticket/tests/existing_work.rs`](../crates/adlc-ticket/tests/existing_work.rs), [`approval.rs`](../crates/adlc-ticket/tests/approval.rs) | Capped record shape, core-owned fields, added approval binding and unchanged normal approval digests (contract 3 and 4, issue #324) |
| [`adlc-packs/tests/base_proof.rs`](../crates/adlc-packs/tests/base_proof.rs) | Base comparison and conditional head-run vectors, raw base export, test globs, symlink refusal, scopes, cleanup, frozen deletions and structured evidence (contract 6 and 9.2, issue #324) |
| [`adlc-core/tests/existing_work_steps.rs`](../crates/adlc-core/tests/existing_work_steps.rs), [`run_passes_gate.rs`](../crates/adlc-core/tests/run_passes_gate.rs) | Normal-check comparison, proof freeze, statement and certificate evidence, and `existing_work_run_passes_gate` (contract 6, 9.2 and 10, issue #324) |
| [`adlc-gate/tests/existing_work.rs`](../crates/adlc-gate/tests/existing_work.rs), [`adlc-core/tests/verify.rs`](../crates/adlc-core/tests/verify.rs) | Trusted-base bindings, required proof and spec-diff, frozen files, clean rebases, bounded status/JSON reports and CLI chain verification (contract 9.2 and 10, issue #324) |
| [`adlc-ticket/tests/spec.rs`](../crates/adlc-ticket/tests/spec.rs), [`approval.rs`](../crates/adlc-ticket/tests/approval.rs), [`adlc-core/tests/approval_signing.rs`](../crates/adlc-core/tests/approval_signing.rs) | The spec's two parts around the `---` line, the Appendix parts with `### Checks` last, the refusals and their fixes, wrapped Done-when items, and the text an approval covers and shows (contract 3 and 4, issues #293 and #371) |
| [`adlc-core/tests/signals.rs`](../crates/adlc-core/tests/signals.rs) | `spec_paths_*` checks the parser boundary, whole-text fallback, ignored run paths, and signal routing at plan and questions (contract 5, issue #445) |
| [`adlc-core/tests/approval_signing.rs`](../crates/adlc-core/tests/approval_signing.rs) | `chat_answers_other_than_approve_sign_nothing` and `chat_stopped_approval_prompt_reoffers_the_prompt` check the reply and recovery without signing (contract 7.2, issue #445) |
| [`adlc-paths/tests/lifecycle.rs`](../crates/adlc-paths/tests/lifecycle.rs) | `read_only_step_denials_say_how_to_finish_without_writing` checks recovery for writes to frozen files and files outside the step (contract 8, issue #445) |
| [`vectors/evidence/patch-id.jsonl`](vectors/evidence/patch-id.jsonl) | Exact run-data names, including owner-granted reviewer rounds in 1 through 255 (the `u8` counter's range), unlisted and case-variant negatives (contract 9.2, issues #296 and #308); head gitlinks at root and nested paths turn exemptions off (#317). Stable and verbatim runners, plus evidence and gate tests for symlinks inside or into `.adlc` |
| [`adlc-core/tests/certificate.rs`](../crates/adlc-core/tests/certificate.rs) | `certificate_pushes_run_branch_at_certified_commit`, `start_does_not_push_the_run_branch`, `certificate_fast_forwards_older_remote_branch`, `diverged_remote_branch_refuses_and_pushes_nothing`, `remote_branch_ahead_of_certificate_refuses`, `retry_republishes_branch_when_it_differs`, `default_branch_is_not_pushed` and `default_branch_without_origin_head_is_not_pushed` (contract 6 and 9.3, issue #226) |
| [`adlc-core/tests/init.rs`](../crates/adlc-core/tests/init.rs) | Root detection, workspace header forms, default models, owned-key validation, byte-preserving append, idempotence, untouched refusals and guide flags checked against their own verb (contract 7.1 and 12, issues #235 and #260) |
| [`adlc-core/tests/dashboard.rs`](../crates/adlc-core/tests/dashboard.rs), [`dashboard_render.rs`](../crates/adlc-core/tests/dashboard_render.rs), [`dashboard_live.rs`](../crates/adlc-core/tests/dashboard_live.rs), [`adlc-core/src/dashboard/tests.rs`](../crates/adlc-core/src/dashboard/tests.rs) | Repository registration, linked worktrees, states, ordering, JSON fields, rendering and interaction (contract 7.1, 12 and 13, issue #332). Rust tests cover the multi-repository filesystem and controlled clock; existing request/rule JSONL vectors have no matching fixture format. |
| [`adlc-core/tests/cli.rs`](../crates/adlc-core/tests/cli.rs), [`adlc-core/src/human_output.rs`](../crates/adlc-core/src/human_output.rs) | Human-readable CLI output and JSON compatibility (contract 7.1, issue #618). |
| [`adlc-core/tests/planning.rs`](../crates/adlc-core/tests/planning.rs) | A check that repeats `test.command` or a `test.scopes` command is refused at plan and questions; a narrower check passes (contract 6, issue #277) |
| [`adlc-core/src/planning.rs`](../crates/adlc-core/src/planning.rs), [`build_steps.rs`](../crates/adlc-core/src/build_steps.rs), [`adlc-review/tests/round.rs`](../crates/adlc-review/tests/round.rs) | `rendered_planner_brief_checks_existing_behavior`, `revision_briefs_make_changed_test_entries_conditional`, `test_first_briefs_check_tool_availability_and_filter_edges` and `tests_prompt_flags_missing_ci_tools_and_filter_edges` check that the test plan, test-first and the tests reviewer name CI tools and bare `--` filters (contract 4 and 6, issues #405 and #406) |
| [`adlc-core/src/build_steps.rs`](../crates/adlc-core/src/build_steps.rs), [`engine.rs`](../crates/adlc-core/src/engine.rs), [`adlc-core/tests/mutation_step.rs`](../crates/adlc-core/tests/mutation_step.rs) | `mutation_brief_and_instruction_name_the_notes_shape`, `handover_after_invalid_notes_names_the_fix_and_retry_grants_fresh_tries` and `retry_grants_a_fresh_set_of_tries` pin notes guidance, the last refusal's next action in handovers and 3 fresh tries after `retry` (contract 7.2, issue #259) |
| [`adlc-core/tests/doctor_checks.rs`](../crates/adlc-core/tests/doctor_checks.rs), [`doctor.rs`](../crates/adlc-core/tests/doctor.rs), [`init.rs`](../crates/adlc-core/tests/init.rs), [`adlc-core/src/doctor.rs`](../crates/adlc-core/src/doctor.rs) unit tests | Injected signing, gateway and authentication checks; missing-piece fixes, zero exit and final `OK`; stalled authentication deadline and quick exit status (contract 7.1, issues #235 and #260) |
| [`adlc-core/tests/full_lifecycle.rs`](../crates/adlc-core/tests/full_lifecycle.rs), [`adlc-evidence/tests/publication.rs`](../crates/adlc-evidence/tests/publication.rs) | Full lifecycle checks the remote branch at the certified commit before pull-request; `branch_publication_runs_no_hooks` checks source and destination hooks stay off (contract 6 and 9.3, issue #226) |
| [`vectors/evidence/scrub.jsonl`](vectors/evidence/scrub.jsonl) | Repeatable redaction before storing raw evidence (contract 9.4, issue #38); string parts join at run time |
| [`packs/rust/test-repo/`](packs/rust/test-repo) | The Rust pack's test repository: a failing, a passing, a hollow and a strong test (contract 11.1) |
| [`packs/typescript/test-repo/`](packs/typescript/test-repo) | The TypeScript fixture; pack scenarios in [`adlc-packs/tests`](../crates/adlc-packs/tests) check mutation outcomes, steps, command overrides and literal `{files}` arguments (contract 6 and 11.1) |
| [`adlc-core/tests/typescript_lifecycle.rs`](../crates/adlc-core/tests/typescript_lifecycle.rs), [`adlc-packs/tests/manifest.rs`](../crates/adlc-packs/tests/manifest.rs) | Before freezing tests, refuse TypeScript type and lint errors, allow a missing export, and leave type errors outside the changed test files to static-checks; validate the pack opt-in (contract 6 and 11.1, issue #422) |
| [`adlc-packs/tests/filters.rs`](../crates/adlc-packs/tests/filters.rs) | Scratch-repository filter scenarios: raw changed files and lines, required drivers never run, staged and committed-equals-base edits, and smudge-only differences (contract 11.1, issue #77) |
| [`adlc-packs/tests/forged_state.rs`](../crates/adlc-packs/tests/forged_state.rs), [`changes.rs`](../crates/adlc-packs/tests/changes.rs), [core wiring](../crates/adlc-core/src/build_steps.rs) | Scratch-repository frozen/build cache forgeries, missing passing test-first statement, index flags, absent sparse entries and pinned local trust limits (contract 11.1 and 13, issue #59) |

## Run it

A `tool-before` vector may set `context.testConfigRepair` to `true` to exercise the writable test-command repair guard.
Omitting it uses the normal step guard.

Dashboard review regressions in the linked Rust tests also pin fixed finish/wait clocks, warnings and corrupt-index
repair, bounded registration locks, skipped closed-run logs, native path encoding, full-path lock suffixes, relative
overrides and lenient stop summaries. Windows-only path tests cover drive and UNC verbatim prefixes.

```sh
cargo test -p adlc-conformance                                  # the data only
bash scripts/ci-conformance.sh                                 # build once, check the binary
```

CI runs the binary checks on every pull request through [`scripts/ci-conformance.sh`](../scripts/ci-conformance.sh)
on Linux, macOS and Windows. On Windows, only tool-before fixtures with nonempty `symlinks` print
`needs Unix symlinks (fixture.symlinks)` and do not run. All other skips fail the run.
The script sets an absolute `ADLC_NEXT_BIN` and keeps the test output in a log under `target/`.

Without `ADLC_NEXT_BIN`, the checks of the binary return at once and print `skipped: ADLC_NEXT_BIN not set (<test>)`.
The checks of the data always run: every file parses, matches its schema, and has unique ids; the glob vectors agree with
a reference matcher; the test repository's tests do what their vectors say. With `ADLC_NEXT_BIN` set to a path that is
not a working binary, the checks fail and say so.

The early return is used instead of `#[ignore]` because `#[ignore]` cannot read the environment: the tests would stay
off even with the binary present, until someone also passed `--ignored`. With the early return, setting the variable is
the one switch, in CI and on a laptop.

The binary-missing adapter check always runs against the [OpenCode shim](../adapters/opencode/index.ts), with a fake
plugin context and a binary path that does not exist. Its fixtures cover open runs, unreadable runs, repositories
without runs, and directories outside Git. It does not use `ADLC_NEXT_BIN`. Node is required for shim tests:
without it, local tests print `skipped: node not found (<test>)`; when `CI` is set, missing Node fails the test.
The core's adapter integration tests use Cargo's built binary and run with `ADLC_NEXT_BIN` unset.
Dispatch vectors run in-process through `cargo test -p adlc-core --test adapter_ops dispatch_vectors`;
the same vectors also run over Serve through `cargo test -p adlc-core --test dispatch_vectors`. Neither needs a model call.
Each dispatch vector supplies a required `models` object, written as the `models` section of `.adlc/config.json`.
The core's mutator integration tests also run all mutator vectors against Cargo's built binary, including the hollow and strong fixture tests.

Reviewer-choice vectors run through `cargo test -p adlc-review --test choice reviewer_choice_vectors_pass`.
They use the library runner, not a binary conformance area. A binary area can follow.

Existing-work vectors run in process through `cargo test -p adlc-core --test existing_work_vectors` and
`cargo test -p adlc-packs --test base_proof base_proof_vectors_run_in_process`. This crate checks their schemas;
they have no binary conformance area.
`entry` uses local facts only. `owner.reviewPages` holds response lengths, not more review records;
`submittedOrder` orders reviews independently of their array order. Expected owner lists contain logins.
`intent.expect.words` holds sorted distinct cleaned words from the selected source. When neither qualifies, it
holds commit words if nonempty, otherwise pull request words. Its fixed filler list is `wip`, `fix`, `update`,
`changes`, `tweak`, `cleanup`, `temp`, `misc`, `more`, `again`. Words are lowercased; `add` and `for` are not filler.
In proof vectors, a null exit without a timeout means a signal, except when tests are not required:
then neither run is needed and `no-tests-required` records a freeze without a test claim.
Optional `runC` models two isolated exports when intent source is `request` and a test path changed after recorded
head `H`: `base` runs H alone (C1), and `withTests` runs a fresh H tree with the `H..HEAD` test changes (C2).
A/B must prove the base comparison first. The new tests must fail on H's tree where H's own tests pass.
A nonzero C1 exit is `base-proof-red-at-head`; a zero C2 exit is `base-proof-passes-at-head`. Neither may time out
or receive a signal. All four runs use the same step budget. Structured `adlc.base-proof/1` evidence adds optional
`runC`, `{"base":<C1 exit>,"withTests":<C2 exit>}` or null. Logs are `run-c1.log` and `run-c2.log` under
`output/base-proof/`. Other intent sources and no tests changed after H skip C.
Known limit: with no test changed after H, extra requested work is guarded only by the approved `Check N`.

Known gaps presence is enforced at planning for all existing-work runs; blank is missing and `None.` is valid.
The gate refuses the section in chains without `existing-work` and requires it for intent source `request` only.
Older existing-work chains with other intent sources may omit it; the gate tests pin that compatibility.

TypeScript pack scenarios run with `cargo test -p adlc-packs`. Install Node 24 and run
`npm ci --ignore-scripts --no-audit --no-fund` in `packs/typescript/test-repo` (relative to this folder).
Tests never install tools: missing Node or fixture dependencies print a named skip locally and fail when `CI` is set.
Mutation baselines and failed mutants without a recognized test failure run the owning pack's `syntaxCheck`.
Install the TypeScript fixture dependencies before running binary mutation vectors too. TypeScript's check uses
`--noCheck`; a type-only failure still counts as killed. Pack tests pin this known limit, sealed-ticket test
requirements, full timeout recording, baseline reuse, version-based cache misses and recovery that preserves later edits.

The replacement-record tests in [`adlc-packs/tests/config.rs`](../crates/adlc-packs/tests/config.rs) use the portable
`git --version` no-op. They pin passing replacements, inactive overrides, an empty replacement list, and stale-record
removal on failure. Missing or malformed records require rerunning static checks. The
[`run_passes_gate`](../crates/adlc-core/tests/run_passes_gate.rs) integration test checks that a produced statement
names `replaced:typescript/security-lint` and that its digest pins raw evidence holding the replacement command.
The statement vector checks that entry's stored shape; it does not execute a replacement. A replacement is recorded,
not judged, and the gate does not warn on it (contract 9.2 and 11.1, issue #71).

## Section map

Each row of [contract section 15](../docs/contract.md#15-versions-and-tests) maps to these checks.
Each new adapter must add its own scripted run to the Adapter row.

| Section | Tests |
|---|---|
| Signals, path rules, secret scrub, statement checks | [`adlc-conformance/tests/core.rs::signals_rules_and_steps`](../crates/adlc-conformance/tests/core.rs), [`adlc-conformance/tests/core.rs::path_rules_glob`](../crates/adlc-conformance/tests/core.rs), [`adlc-conformance/tests/core.rs::path_rules_tool_before`](../crates/adlc-conformance/tests/core.rs), [`adlc-conformance/tests/core.rs::scrub_vectors`](../crates/adlc-conformance/tests/core.rs), [`adlc-conformance/tests/core.rs::statements_vectors`](../crates/adlc-conformance/tests/core.rs); [`adlc-signals/tests/vectors.rs::rule_vectors_pass`](../crates/adlc-signals/tests/vectors.rs), [`adlc-signals/tests/vectors.rs::step_vectors_pass`](../crates/adlc-signals/tests/vectors.rs); [`adlc-paths/tests/vectors.rs::glob_vectors_pass`](../crates/adlc-paths/tests/vectors.rs), [`adlc-paths/tests/vectors.rs::tool_before_vectors_pass`](../crates/adlc-paths/tests/vectors.rs); [`adlc-evidence/tests/evidence.rs::scrub_vectors_match_the_pure_function`](../crates/adlc-evidence/tests/evidence.rs), [`adlc-evidence/tests/chain.rs::vectors_match_check_statements`](../crates/adlc-evidence/tests/chain.rs) |
| Steps, refusals, `done` rules, resume | [`adlc-core/tests/lifecycle.rs::done_before_write_is_not_ready_then_accepted`](../crates/adlc-core/tests/lifecycle.rs), [`adlc-core/tests/lifecycle.rs::kill_mid_step_resumes_with_new_session`](../crates/adlc-core/tests/lifecycle.rs), [`adlc-core/tests/full_lifecycle.rs::rust_fixture_runs_every_step_to_a_pull_request`](../crates/adlc-core/tests/full_lifecycle.rs), [`adlc-core/tests/mutation_step.rs::survivor_refused_blank_explanation_refused_nonblank_accepted_without_rerun`](../crates/adlc-core/tests/mutation_step.rs), [`adlc-core/tests/adapter_ops.rs::command_text_without_arguments_resumes`](../crates/adlc-core/tests/adapter_ops.rs), [`adlc-core/tests/tool_before.rs::a_step_decides_what_the_session_and_its_subagents_may_write`](../crates/adlc-core/tests/tool_before.rs) |
| Existing work (**Proposed #324**) | [`adlc-core/tests/existing_work_vectors.rs::entry_vectors_pass`](../crates/adlc-core/tests/existing_work_vectors.rs), [`adlc-core/tests/existing_work_vectors.rs::owner_vectors_pass`](../crates/adlc-core/tests/existing_work_vectors.rs), [`adlc-core/tests/existing_work_vectors.rs::intent_vectors_pass`](../crates/adlc-core/tests/existing_work_vectors.rs), [`adlc-packs/tests/base_proof.rs::base_proof_vectors_run_in_process`](../crates/adlc-packs/tests/base_proof.rs), [`adlc-core/tests/existing_work.rs::first_done_reads_owner_and_intent_once`](../crates/adlc-core/tests/existing_work.rs), [`adlc-core/tests/existing_work_steps.rs::base_proof_statement_has_base_proof_evidence_and_existing_work_evidence`](../crates/adlc-core/tests/existing_work_steps.rs), [`adlc-gate/tests/existing_work.rs::existing_work_chain_passes`](../crates/adlc-gate/tests/existing_work.rs), [`adlc-core/tests/run_passes_gate.rs::existing_work_run_passes_gate`](../crates/adlc-core/tests/run_passes_gate.rs) |
| Packs | [`adlc-conformance/tests/rust_test_repo.rs::run_tests_vectors_hold_on_the_test_repo`](../crates/adlc-conformance/tests/rust_test_repo.rs), [`adlc-conformance/tests/core.rs::mutator_test_repos`](../crates/adlc-conformance/tests/core.rs), [`adlc-packs/tests/typescript_test_repo.rs::typescript_fixture_tests_have_their_declared_outcomes`](../crates/adlc-packs/tests/typescript_test_repo.rs), [`adlc-packs/tests/typescript_mutation.rs::fixture_hollow_and_strong_mutation_vectors`](../crates/adlc-packs/tests/typescript_mutation.rs) |
| Lint rules | [`adlc-lint/tests/engine/rust_rules.rs::rust_rules_compile_match_exactly_and_cover_the_table`](../crates/adlc-lint/tests/engine/rust_rules.rs), [`adlc-lint/tests/engine/typescript_rules.rs::typescript_cases_match_exactly_on_both_grammars`](../crates/adlc-lint/tests/engine/typescript_rules.rs), [`adlc-lint/tests/engine/rule_cases.rs::ignore_vectors_match_engine_behavior`](../crates/adlc-lint/tests/engine/rule_cases.rs) |
| Adapter | [`adlc-conformance/tests/core.rs::adapter_serve`](../crates/adlc-conformance/tests/core.rs), [`adlc-conformance/tests/core.rs::adapter_binary_missing`](../crates/adlc-conformance/tests/core.rs), [`adlc-core/tests/opencode_adapter.rs::opencode_shim_drives_a_run`](../crates/adlc-core/tests/opencode_adapter.rs) |
| The whole run | [Real-model checkpoint](../docs/checkpoints/m0.1.md) |

Patch-id checks:

- [`adlc-evidence/tests/patch_id.rs::head_gitlinks_keep_run_data_in_both_patch_ids`](../crates/adlc-evidence/tests/patch_id.rs) covers root, nested and `.adlc/` gitlinks, and base-only removals.
- [`adlc-gate/tests/gate.rs::head_gitlink_keeps_run_data_after_build_and_fails_verify`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-evidence/tests/patch_id.rs::run_data_patch_id_vectors`](../crates/adlc-evidence/tests/patch_id.rs)
- [`adlc-gate/tests/gate.rs::run_data_verbatim_patch_id_vectors`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_vectors_check_matching_subject_0`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_vectors_check_matching_subject_1`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_vectors_check_matching_subject_2`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_vectors_check_matching_subject_3`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_vectors_check_matching_subject_4`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_vectors_check_matching_subject_5`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_vectors_check_matching_subject_6`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_vectors_check_matching_subject_7`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_matching_subject_slices_cover_every_vector_once`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_after_build_passes_verify`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_amended_into_head_matches_verbatim_subject`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_after_rebase_matches_verbatim_subject`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::code_named_like_run_data_after_build_fails_verify`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::symlink_named_like_run_data_after_build_fails_verify`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-gate/tests/gate.rs::run_data_only_change_fails_verify`](../crates/adlc-gate/tests/gate.rs)
- [`adlc-core/tests/review_statements.rs::review_statement_keeps_patch_id_after_run_data_commit`](../crates/adlc-core/tests/review_statements.rs).

The patch-id vectors' optional `headGitlink` adds an unchanged gitlink at that
path in both compared heads. `exempt` still describes the path's pure name/mode
rule; a head gitlink overrides it for both patch-id modes and gate verification.
Lint vectors do not accept size limits. Small-limit and runtime-built 5 MiB
checks live in [`size_limits.rs`](../crates/adlc-lint/tests/engine/size_limits.rs).
They pin excluded lockfile, binary and generated types, selected source and JSON
types, and the pure-rename exception. [Real-git lint-step tests](../crates/adlc-packs/tests/support/lint_step.rs)
check the lockfile bump and distinguish a pure rename from an edit, mode change,
copy or source that grew past the limit. Pure renames keep a skipped-text entry.
The exception needs the same text-rule selection at both paths, across every
document and with the source's own test-file flag. Engine cases cover document
globs, rule globs, excludes, test selection and advice severity. Two-run Git cases
refuse lockfile-to-Python, lockfile-to-shell and test-to-source renames. Selection
alone does not prove the base content was scanned.
The [common vectors](vectors/lint/common.jsonl) pin the run-data rule's type
excludes and still-selected YAML and plain text. JSON, minified files and maps
are blind spots for that rule, whatever their content (contract §9.2).

## How the runner calls the binary

**Proposed.** The contract does not define these yet. The first core pull request settles them, with the contract.

- `adlc-next conformance <area>`, for `glob`, `tool-before`, `signing`, `local-signature`, `signals`, `statements`, `scrub`, `substitute`, `run-tests` and `mutate`. JSON Lines on
  stdin; one reply line per input line, in order, each with the input's `id`. An input is the vector without `section`,
  `issue`, `note` and its expected answer. For `run-tests` and `mutate`, `repo` is an absolute path to a fresh copy of
  the test repository, and `mutate` also gets `"pack": "rust"` or `"pack": "typescript"`.
- `adlc-next serve` (contract 7.3), in a new git repository with no run, one request and one reply at a time. Requests
  are `{ "id", "session", "op", … }`, as in the adapter spike.

The expected reply fields are in the checks in [`tests/core.rs`](../crates/adlc-conformance/tests/core.rs).

## Add a vector

1. Add one line to the matching `.jsonl` file. Give it an `id` that says what it checks, and the contract `section` it
   checks. Add `issue` for the issue that plans the code, and `note` when the reason is not plain.
2. A new file, or a new field, needs an entry in [`schema.rs`](../crates/adlc-conformance/src/schema.rs).
3. Run `cargo test -p adlc-conformance`.

A vector states the contract, so never change an expected answer to make a build pass. If a vector is wrong, say so in
the pull request.

Test-repo packs are listed in [`test-repo-packs.txt`](../crates/adlc-conformance/test-repo-packs.txt).
The schema and both binary runners use its shared constant. Every listed pack must have its vector file;
unlisted pack files are rejected.

### Path fixtures

Signal-rule files accept an optional boolean `mode`: `true` means a tracked mode changed,
or a newly added file is executable. Omitting it means no mode-based signal.
The optional `chainSignals` list supplies ids kept from a checked statement chain, with `from: "chain"`.
The optional boolean `baseConfigUnreadable` models a base object that cannot be read. When true, rule evaluation
refuses `base-config-unreadable` before defaults or judgments (§12).
`signals.config.base-unreadable` pins the refusal's code and empty output. The core's read and type checks are tested
in `crates/adlc-core/src/signals.rs`.

Tool-before vectors accept optional strings `expect.reasonContains` and `expect.nextContains`. Both runners check
these against the corresponding reply fields. Set `context.eval: true` to model an open eval run.

Tool-before vectors may have a `fixture` object with `dirs` and `files` (lists of names), and `symlinks` (a list of
`{ "path", "target" }` objects). Directory, file and link names are relative to a fresh scratch folder. Names must have
no empty, `.` or `..` parts, backslashes or colons. Files start empty.

Link targets are kept as written. Relative targets start at the link's own folder and may contain `.` and `..`.
Absolute targets use `{fixture}` or start with `{fixture}/`, which expands to the canonical scratch path. After folding `.` and `..`,
every target must stay inside scratch. Targets may be missing. Backslashes and colons are not allowed.

The runner replaces `{fixture}` in `context` and `request` with the canonical scratch path, using `/` and no verbatim
prefix on Windows. It removes `fixture` before sending the input. Only symlink fixtures need Unix; folders and files
run on every host. The library vector tests run supported fixtures even when `ADLC_NEXT_BIN` is unset.

## The rule

**A change to the contract ships with its vector change, in the same pull request** (contract 15). A change to a vector
that the contract does not back needs a contract change too.
