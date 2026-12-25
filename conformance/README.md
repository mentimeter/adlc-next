# Conformance suite

This folder is the executable form of [`docs/contract.md`](../docs/contract.md). It holds data that states what the
`adlc-next` binary must do. The runner in [`crates/adlc-conformance`](../crates/adlc-conformance) checks the binary
against that data.

## Run it

```sh
cargo test -p adlc-conformance                                  # the data only
bash scripts/ci-conformance.sh                                 # build once, check the binary
```

- The data checks always run. Every file must parse, match its schema and have unique ids.
- The glob vectors must agree with a reference matcher. The test repositories' tests must do what their vectors say.
- The binary checks need `ADLC_NEXT_BIN`. [`scripts/ci-conformance.sh`](../scripts/ci-conformance.sh) sets it to an
  absolute path. The script keeps the test output in a log under `target/`.
- Without `ADLC_NEXT_BIN`, each binary check returns at once and prints `skipped: ADLC_NEXT_BIN not set (<test>)`.
- When `ADLC_NEXT_BIN` names a path that is not a working binary, the checks fail and say so.

The binary checks use an early return, not `#[ignore]`. `#[ignore]` cannot read the environment. The tests would stay
off until someone also passed `--ignored`. With the early return, the variable is the only switch.

### In CI

CI runs [`scripts/ci-conformance.sh`](../scripts/ci-conformance.sh) on every pull request on Linux. It runs on macOS
and Windows when a pull request has the `ci:mac` or `ci:windows` label, or by hand. Every skip fails the run, with one
exception. On Windows, a `tool-before` vector with a nonempty
`fixture.symlinks` prints `needs Unix symlinks (fixture.symlinks)` and does not run.

### Vectors that run in process

Some vectors run through a library or the core, not through a binary area. This crate checks only their schemas.

| Vectors | Command |
|---|---|
| Lint | `cargo test -p adlc-lint --test engine` |
| Reviewer choice | `cargo test -p adlc-review --test it choice::reviewer_choice_vectors_pass` |
| Team rules | `cargo test -p adlc-review --test it team_rules::team_rule_vectors_pass` |
| Rule controls | `cargo test -p adlc-review --test it team_rules::rule_control_vectors_pass` |
| Team lint rules | `cargo test -p adlc-packs --test it steps::team_lint_vectors_pass` |
| Dispatch, in process | `cargo test -p adlc-next --test cli -- adapter_ops::dispatch_vectors` |
| Dispatch, over Serve | `cargo test -p adlc-next --test it dispatch_vectors::` |
| Retroactive mode | `cargo test -p adlc-next --test it retroactive_vectors::` |
| Pull request feedback | `cargo test -p adlc-next --test cli feedback::feedback_vectors_pass` |
| Feedback round item choice | `cargo test -p adlc-next --test cli feedback::reopen_vectors_pass` |
| Feedback round page request | `cargo test -p adlc-next --test cli feedback::reopen_page_vectors_pass` |
| Feedback round recovery | `cargo test -p adlc-next --test it run_passes_gate::reopen_recover_vectors_pass` |
| Stacked pull requests | `cargo test -p adlc-gate --test it stack::stack_vectors_pass` |
| Certificate ref or branch mirror | `cargo test -p adlc-gate --test it publication::publication_source_vectors_pass` |
| Feedback round certificate at the gate | `cargo test -p adlc-gate --test it gate::feedback_round_vectors_pass` |
| Review eval of a team rule change | `cargo test -p adlc-gate --test it gate::review_eval_vectors_pass` |
| Review calibration set | `cargo test -p adlc-review --test it duplicates::calibration_vectors_pass` |
| Check lines | `cargo test -p adlc-next --test it run_hygiene_vectors::check_line_vectors` |
| Step table | `cargo test -p adlc-next --test it step_table_vectors::` |
| Spend lines | `cargo test -p adlc-next --test it premortem::spend_line_vectors_pass` |
| Approval record | `cargo test -p adlc-ticket --test it approval::approval_record_vectors_pass` |
| `stats` rows and refusals | `cargo test -p adlc-next --test it learn::stats_vectors_pass` |
| Spec examples, shadow mode | `cargo test -p adlc-next --test it learn::spec_examples_vectors_pass` |
| Done-when table | `cargo test -p adlc-core --lib pull_request_step::evidence_table` |
| Signals that an approval covers | `cargo test -p adlc-signals --test it vectors::approval_vectors_pass` |
| Config-only classifier | `cargo test -p adlc-signals --test it config_only_vectors::config_only_vectors_pass` |
| Exhaustive globs | `cargo test -p adlc-paths --test it vectors::glob_vectors_pass` |
| Exhaustive level rules | `cargo test -p adlc-signals --test it vectors::step_vectors_pass` |
| Base proof | `cargo test -p adlc-packs --test it base_proof::base_proof_vectors_run_in_process` |
| Measurement verdict | `cargo test -p adlc-packs --test it measure_verdict_vectors::measure_verdict_vectors_pass` |
| Switched-build verdict | `cargo test -p adlc-packs --test it mutation_switched::switch_verdict_vectors_pass` |
| Fixture marker | `cargo test -p adlc-packs --test it steps::fixture_marker_vectors_pass` |
| Finding fingerprints, their checks and `learn report` clusters | `cargo test -p adlc-next --test it learn::findings_vectors_pass` |
| `learn propose` fields, sanitizer and candidates | `cargo test -p adlc-next --test it learn_propose::propose_vectors_pass` |
| The learn workflow's safety check | `cargo test -p adlc-next --test it learn_ci::ci_vectors_pass` |
| `learn propose --retire` settings, decay, ledger and targets | `cargo test -p adlc-next --test it learn_retire::retire_vectors_pass` |
| Visual-check compare | `cargo test -p adlc-evidence --test it visual::compare_vectors_pass` |
| Visual-check ladder | `cargo test -p adlc-packs --test it visual_check_vectors::ladder_vectors_pass` |
| TypeScript pack scenarios | `cargo test -p adlc-packs` |

- Dispatch vectors need no model call.
- The core's adapter and mutator integration tests use Cargo's built binary. They run with `ADLC_NEXT_BIN` unset.
- The core's mutator tests run every mutator vector, including the hollow and strong fixture tests.

### Tools the tests need

Tests never install tools. A missing tool prints a named skip locally. When `CI` is set, a missing tool fails the test.

- **Node.** The binary-missing adapter check runs the [OpenCode shim](../adapters/opencode/index.ts). It uses a fake
  plugin context and a binary path that does not exist. It needs Node, not `ADLC_NEXT_BIN`. Without Node, it prints
  `skipped: node not found (<test>)`. The npm uninstall detection test also needs Node.
- **Node for Claude Code.** The Claude Code vectors run the [hook file](../adapters/claude-code/hook.mjs) with Node,
  as Claude Code does. The binary-missing ones need no `ADLC_NEXT_BIN`; the others need it.
- **`/usr/bin/script`.** The lifecycle terminal check needs it on macOS and Linux.
- **TypeScript fixture.** Install Node 24. Then install the fixture dependencies before the pack scenarios and the
  binary mutation vectors:

```sh
cd packs/typescript/test-repo
npm ci --ignore-scripts --no-audit --no-fund
```

Without them, the TypeScript mutation vectors print `skipped: … is missing in …` locally and fail when `CI` is set.
- **Ruby.** Install Ruby 3.2 or newer. The Ruby fixture needs no gems, because its tests use Minitest, which ships
  with Ruby. Without Ruby, the Ruby mutation vectors and the Ruby syntax-check test print `skipped: …` locally. They
  fail when `CI` is set.
- **Python.** Install Python 3 with pytest, Ruff and mypy. [`scripts/python-tools.sh`](../scripts/python-tools.sh)
  installs the versions that CI uses into a new virtual environment; put its `bin` folder first on `PATH`. Without
  them, the Python pack scenarios and the Python mutation vectors print `skipped: …` locally. They fail when `CI` is
  set.
- **Go.** Install Go 1.21 or newer. The Go module fixture needs no dependencies. Without Go, the Go pack scenarios print
  `skipped: …` locally. They fail when `CI` is set.

## What is here

| Folder | What it holds | Contract |
|---|---|---|
| [`vectors/lint/`](vectors/lint) | Pack and common lint rules, changed lines and reasoned ignores | 11.3 |
| [`vectors/review/`](vectors/review) | Reviewer choice by path and size, base settings, validation and calibration sets | 5, 11.2, 12 |
| [`vectors/signals/`](vectors/signals) | Signal rules, practice signals of external packs, their steps, `why` replies, optional pull-request tail order | 5, 6, 7.2 |
| [`vectors/retroactive/`](vectors/retroactive) | Entry, owner, intent, config-only and base-proof decisions | 6, 7.2 |
| [`vectors/feedback/`](vectors/feedback) | Which pull request feedback is listed, its order, groups and reply drafts, and feedback round recovery | 6 |
| [`vectors/gate/`](vectors/gate) | Stacked pull requests, the certificate ref, test growth, feedback round certificates and review evals | 10 |
| [`vectors/planning/`](vectors/planning) | Run folder, spec readability, check lines, validation retries, ignore repair, stage hygiene, locked-ticket approval, owner waits, the settle question, eval stop replies, decision links | 3, 4, 7.1, 7.2, 7.5 |
| [`vectors/run-state/`](vectors/run-state) | The run's `step-table.json` binding, spend lines, `stats` rows and the run record | 7.1, 7.4, 13 |
| [`vectors/path-rules/`](vectors/path-rules) | Globs of `mayWrite` and protected paths, and `tool-before` decisions | 8 |
| [`vectors/mutator/`](vectors/mutator) | The `substitute` rule format, and mutation runs on the test repositories | 6, 11.1 |
| [`vectors/adapter/`](vectors/adapter) | `serve` exchanges, dispatch names and prompts, the shim with no binary, Claude Code hooks | 7.3, 8 |
| [`vectors/signing/`](vectors/signing) | Host verification, allowed domains, person approval, local signature shape, delegated run signers | 9.3, 10, 12 |
| [`vectors/evidence/`](vectors/evidence) | Statement shape and chains, run-data patch ids, secret scrub | 6, 9.2, 9.4 |
| [`vectors/test-first/`](vectors/test-first) | Output lines that say a test fixture did not run, and what a failed pytest run proves | 6 |
| [`packs/rust/test-repo/`](packs/rust/test-repo) | The Rust pack's failing, passing, hollow and strong tests | 11.1 |
| [`packs/typescript/test-repo/`](packs/typescript/test-repo) | The TypeScript pack's failing, passing, hollow and strong tests | 11.1 |
| [`packs/ruby/test-repo/`](packs/ruby/test-repo) | The Ruby pack's failing, passing, hollow and strong tests | 11.1 |
| [`packs/python/`](packs/python) | The Python pack's `uv` workspace, single project and mixed-language repository, and its test repository with failing, passing, hollow and strong tests | 6, 11.1 |
| [`packs/go/module/`](packs/go/module) | The Go pack's synthetic module: a package, a package that imports it and an unrelated package | 11.1 |
| [`live-run.md`](live-run.md) | The end-to-end check with real models | 15 |

Test-repository packs are listed in [`test-repo-packs.txt`](../crates/adlc-schema/test-repo-packs.txt). The
schema and both binary runners read it. Every listed pack must have its vector file. The schema rejects pack files
that are not listed.

## Tests outside this folder

Many contract checks are scenarios in the crates, not vectors. Start here:

| Area | Contract | Tests |
|---|---|---|
| Retroactive mode | 3, 6, 7.2, 10 | [`adlc-next/tests/it/retroactive.rs`](../crates/adlc-next/tests/it/retroactive.rs), [`adlc-packs/tests/it/base_proof.rs`](../crates/adlc-packs/tests/it/base_proof.rs), [`adlc-gate/tests/it/retroactive.rs`](../crates/adlc-gate/tests/it/retroactive.rs), [`adlc-ticket/tests/it/retroactive.rs`](../crates/adlc-ticket/tests/it/retroactive.rs) |
| Publication namespace | 7.1, 9.1, 9.3, 10 | [`adlc-evidence/tests/it/publication_probe.rs`](../crates/adlc-evidence/tests/it/publication_probe.rs), [`adlc-next/tests/it/publication.rs`](../crates/adlc-next/tests/it/publication.rs), [`adlc-gate/tests/it/publication.rs`](../crates/adlc-gate/tests/it/publication.rs) |
| Stacked pull requests | 3, 10 | [`adlc-gate/tests/it/stack.rs`](../crates/adlc-gate/tests/it/stack.rs), [`adlc-ticket/tests/it/run_fields.rs`](../crates/adlc-ticket/tests/it/run_fields.rs) |
| Spec and approval | 3, 4 | [`adlc-ticket/tests/it/spec.rs`](../crates/adlc-ticket/tests/it/spec.rs), [`adlc-ticket/tests/it/approval.rs`](../crates/adlc-ticket/tests/it/approval.rs), [`adlc-next/tests/it/approval_signing.rs`](../crates/adlc-next/tests/it/approval_signing.rs) |
| Planning | 4, 6, 7.2 | [`adlc-next/tests/it/planning.rs`](../crates/adlc-next/tests/it/planning.rs), [`adlc-next/tests/it/run_hygiene_vectors.rs`](../crates/adlc-next/tests/it/run_hygiene_vectors.rs), [`adlc-next/tests/it/plan_hygiene_stages.rs`](../crates/adlc-next/tests/it/plan_hygiene_stages.rs), [`adlc-ticket/tests/it/decision_links.rs`](../crates/adlc-ticket/tests/it/decision_links.rs) |
| Review rounds | 6 | [`adlc-review/tests/it/round.rs`](../crates/adlc-review/tests/it/round.rs), [`adlc-review/tests/it/harness.rs`](../crates/adlc-review/tests/it/harness.rs), [`adlc-next/tests/it/review.rs`](../crates/adlc-next/tests/it/review.rs) |
| Certificate and run branch | 6, 9.3 | [`adlc-next/tests/it/certificate.rs`](../crates/adlc-next/tests/it/certificate.rs), [`adlc-next/tests/it/full_lifecycle.rs`](../crates/adlc-next/tests/it/full_lifecycle.rs), [`adlc-evidence/tests/it/publication.rs`](../crates/adlc-evidence/tests/it/publication.rs) |
| Patch id | 9.2 | [`adlc-evidence/tests/it/patch_id.rs`](../crates/adlc-evidence/tests/it/patch_id.rs), [`adlc-gate/tests/it/gate.rs`](../crates/adlc-gate/tests/it/gate.rs), [`adlc-next/tests/it/review_statements.rs`](../crates/adlc-next/tests/it/review_statements.rs) |
| Commands for people | 7.1, 12, 13 | [`adlc-next/tests/cli/init.rs`](../crates/adlc-next/tests/cli/init.rs), [`adlc-next/tests/cli/doctor.rs`](../crates/adlc-next/tests/cli/doctor.rs), [`adlc-next/tests/cli/opencode_lifecycle.rs`](../crates/adlc-next/tests/cli/opencode_lifecycle.rs), [`adlc-next/tests/it/dashboard.rs`](../crates/adlc-next/tests/it/dashboard.rs), [`adlc-signals/tests/it/phases.rs`](../crates/adlc-signals/tests/it/phases.rs), [`adlc-next/tests/it/stop.rs`](../crates/adlc-next/tests/it/stop.rs), [`adlc-next/tests/cli/cli.rs`](../crates/adlc-next/tests/cli/cli.rs) |
| Pull request feedback | 6 | [`adlc-next/tests/cli/feedback.rs`](../crates/adlc-next/tests/cli/feedback.rs) |
| Adapter | 7.3, 8 | [`adlc-next/tests/cli/opencode_adapter.rs`](../crates/adlc-next/tests/cli/opencode_adapter.rs), [`adlc-next/tests/cli/adapter_ops.rs`](../crates/adlc-next/tests/cli/adapter_ops.rs) |
| Packs | 6, 11.1 | [`adlc-packs/tests`](../crates/adlc-packs/tests), [`adlc-next/tests/it/typescript_lifecycle.rs`](../crates/adlc-next/tests/it/typescript_lifecycle.rs) |
| Lint size limits | 11.3 | [`size_limits.rs`](../crates/adlc-lint/tests/engine/size_limits.rs), [real-Git lint-step tests](../crates/adlc-packs/tests/support/lint_step.rs) |

Lint vectors do not accept size limits. The size-limit tests build their large inputs at run time.

## Section map

Each row of [contract section 15](../docs/contract.md#15-versions-and-tests) maps to these checks.
Each new adapter must add its own scripted run to the Adapter row.

| Section | Tests |
|---|---|
| Signals, path rules, secret scrub, statement checks | [`adlc-conformance/tests/it/core.rs::signals_rules_and_steps`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-conformance/tests/it/core.rs::path_rules_glob`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-conformance/tests/it/core.rs::path_rules_tool_before`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-conformance/tests/it/core.rs::scrub_vectors`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-conformance/tests/it/core.rs::statements_vectors`](../crates/adlc-conformance/tests/it/core.rs); [`adlc-signals/tests/it/vectors.rs::rule_vectors_pass`](../crates/adlc-signals/tests/it/vectors.rs), [`adlc-signals/tests/it/vectors.rs::step_vectors_pass`](../crates/adlc-signals/tests/it/vectors.rs); [`adlc-signals/tests/it/vectors.rs::practice_vectors_pass`](../crates/adlc-signals/tests/it/vectors.rs); [`adlc-paths/tests/it/vectors.rs::glob_vectors_pass`](../crates/adlc-paths/tests/it/vectors.rs), [`adlc-paths/tests/it/vectors.rs::tool_before_vectors_pass`](../crates/adlc-paths/tests/it/vectors.rs); [`adlc-evidence/tests/it/evidence.rs::scrub_vectors_match_the_pure_function`](../crates/adlc-evidence/tests/it/evidence.rs), [`adlc-evidence/tests/it/chain.rs::vectors_match_check_statements`](../crates/adlc-evidence/tests/it/chain.rs) |
| Steps, refusals, `done` rules, resume | [`adlc-next/tests/it/lifecycle.rs::done_before_write_is_not_ready_then_accepted`](../crates/adlc-next/tests/it/lifecycle.rs), [`adlc-next/tests/it/lifecycle.rs::kill_mid_step_resumes_with_new_session`](../crates/adlc-next/tests/it/lifecycle.rs), [`adlc-next/tests/it/full_lifecycle.rs::rust_fixture_runs_every_step_to_a_pull_request`](../crates/adlc-next/tests/it/full_lifecycle.rs), [`adlc-next/tests/it/mutation_step.rs::survivor_refused_blank_explanation_refused_nonblank_accepted_without_rerun`](../crates/adlc-next/tests/it/mutation_step.rs), [`adlc-next/tests/cli/adapter_ops.rs::command_text_without_arguments_resumes`](../crates/adlc-next/tests/cli/adapter_ops.rs), [`adlc-next/tests/it/tool_before.rs::a_step_decides_what_the_session_and_its_subagents_may_write`](../crates/adlc-next/tests/it/tool_before.rs) |
| Retroactive mode | [`adlc-next/tests/it/retroactive_vectors.rs::entry_vectors_pass`](../crates/adlc-next/tests/it/retroactive_vectors.rs), [`adlc-next/tests/it/retroactive_vectors.rs::owner_vectors_pass`](../crates/adlc-next/tests/it/retroactive_vectors.rs), [`adlc-next/tests/it/retroactive_vectors.rs::intent_vectors_pass`](../crates/adlc-next/tests/it/retroactive_vectors.rs), [`adlc-signals/tests/it/config_only_vectors.rs::config_only_vectors_pass`](../crates/adlc-signals/tests/it/config_only_vectors.rs), [`adlc-packs/tests/it/base_proof.rs::base_proof_vectors_run_in_process`](../crates/adlc-packs/tests/it/base_proof.rs), [`adlc-next/tests/it/retroactive.rs::first_done_reads_owner_and_intent_once`](../crates/adlc-next/tests/it/retroactive.rs), [`adlc-next/tests/it/retroactive_steps.rs::base_proof_statement_has_base_proof_evidence_and_retroactive_evidence`](../crates/adlc-next/tests/it/retroactive_steps.rs), [`adlc-gate/tests/it/retroactive.rs::retroactive_chain_passes`](../crates/adlc-gate/tests/it/retroactive.rs), [`adlc-next/tests/it/run_passes_gate.rs::retroactive_run_passes_gate`](../crates/adlc-next/tests/it/run_passes_gate.rs) |
| Packs | [`adlc-conformance/tests/it/rust_test_repo.rs::run_tests_vectors_hold_on_the_test_repo`](../crates/adlc-conformance/tests/it/rust_test_repo.rs), [`adlc-conformance/tests/it/core.rs::mutator_test_repos`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-packs/tests/it/typescript_test_repo.rs::typescript_fixture_tests_have_their_declared_outcomes`](../crates/adlc-packs/tests/it/typescript_test_repo.rs), [`adlc-packs/tests/it/typescript_mutation.rs::fixture_hollow_and_strong_mutation_vectors`](../crates/adlc-packs/tests/it/typescript_mutation.rs) |
| Lint rules | [`adlc-lint/tests/engine/rust_rules.rs::rust_rules_compile_match_exactly_and_cover_the_table`](../crates/adlc-lint/tests/engine/rust_rules.rs), [`adlc-lint/tests/engine/typescript_rules.rs::typescript_cases_match_exactly_on_both_grammars`](../crates/adlc-lint/tests/engine/typescript_rules.rs), [`adlc-lint/tests/engine/rule_cases.rs::ignore_vectors_match_engine_behavior`](../crates/adlc-lint/tests/engine/rule_cases.rs), [`adlc-packs/tests/it/lint_core_vectors.rs::lint_core_vectors_pass`](../crates/adlc-packs/tests/it/lint_core_vectors.rs) |
| Adapter | [`adlc-conformance/tests/it/core.rs::adapter_serve`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-conformance/tests/it/core.rs::adapter_binary_missing`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-conformance/tests/it/core.rs::adapter_claude_code`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-conformance/tests/it/core.rs::adapter_claude_code_binary_missing`](../crates/adlc-conformance/tests/it/core.rs), [`adlc-next/tests/cli/opencode_adapter.rs::opencode_shim_drives_a_run`](../crates/adlc-next/tests/cli/opencode_adapter.rs) |
| The whole run | [Live run with real models](live-run.md) |

## How the runner calls the binary

The runner drives the binary in two ways. The checks in [`tests/it/core.rs`](../crates/adlc-conformance/tests/it/core.rs)
hold the expected reply fields.

- **`adlc-next conformance <area>`.** The areas are `glob`, `tool-before`, `signing`, `local-signature`, `signals`,
  `statements`, `scrub`, `substitute`, `run-tests` and `mutate`.
  - Input is JSON Lines on stdin. The binary writes one reply line per input line, in order.
  - Each reply carries the input's `id`.
  - An input is the vector without `section`, `issue`, `note` and its expected answer.
  - For `run-tests` and `mutate`, `repo` is an absolute path to a fresh copy of the test repository.
  - `mutate` also gets `"pack": "rust"` or `"pack": "typescript"`.
  - The `mutate` reply has `stages`: the wall time of each stage of the call, in milliseconds.
    [`StageTimes`](../crates/adlc-packs/src/mutation.rs) names the stages.
- **`adlc-next serve`** ([contract 7.3](../docs/contract.md#73-modes-of-the-binary)). It runs in a new Git repository
  with no run. The runner sends one request and reads one reply at a time. Requests are
  `{ "id", "session", "op", … }`.

## Add a vector

1. Add one line to the matching `.jsonl` file.
   - Give it an `id` that says what it checks.
   - Set `section` to the contract section it checks.
   - Optionally set `issue` to the issue that plans the code, and `note` when the reason is not plain.
2. Add an entry in [`adlc-schema`](../crates/adlc-schema/src/lib.rs) for a new file or a new field.
3. Run `cargo test -p adlc-conformance`.

A vector states the contract. Never change an expected answer to make a build pass. If a vector is wrong, say so in the
pull request.

## Vector fields

These fields change how a runner builds the input. The schema lists every field.

### Signal rules

| Field | Meaning |
|---|---|
| `mode` | Optional boolean. `true`: a tracked mode changed, or a new file is executable. Omitted: no mode signal. |
| `chainSignals` | Optional list of signal ids kept from a checked statement chain, with `from: "chain"`. |
| `baseConfigUnreadable` | Optional boolean. `true` models a base config object that cannot be read. |

With `baseConfigUnreadable`, rule evaluation refuses `base-config-unreadable` before defaults or judgments
([contract 12](../docs/contract.md#12-settings-and-policy)). The vector `signals.config.base-unreadable` pins the code
and the empty output. Unit tests in `crates/adlc-core/src/signals.rs` cover the core's read and type checks.

### `tool-before`

| Field | Meaning |
|---|---|
| `expect.reasonContains`, `expect.nextContains` | Optional strings. Both runners check them against the reply fields. |
| `expect.windows` | Optional. On Windows, both runners check it in place of `expect`. It holds `decision`, `reasonContains`, `nextContains` and a required `because` that says why Windows differs. It can only be equal or stricter: when `expect.decision` is `deny`, it is `deny` too. |
| `context.eval` | `true` models an open eval run. |
| `context.testConfigRepair` | `true` uses the writable test-command repair guard. Omitted: the normal step guard. |
| `context.restore` | A pending review restore: `source`, `paths`, `add` and `commit`. Omitted: no restore is pending. See [contract 8](../docs/contract.md#restores-that-a-review-refusal-asks-for). |
| `fixture` | Optional scratch folder: `dirs` and `files` (lists of names) and `symlinks` (`{ "path", "target" }`). |

The [claude-code-cwd vectors](vectors/adapter/claude-code-cwd.jsonl) use the `tool-before` area. Each holds a Claude
Code `PreToolUse` hook input under `hook` in place of `request`. The core maps it as the `pre-tool-use` hook does, then
decides the call. A `hook` whose `cwd` the core refuses gets a `deny` decision.

Fixture rules:

- Names are relative to a fresh scratch folder. Files start empty.
- Names have no empty, `.` or `..` parts, no backslashes and no colons.
- Link targets are kept as written. A relative target starts at the link's own folder and may contain `.` and `..`.
- An absolute target is `{fixture}` or starts with `{fixture}/`. `{fixture}` expands to the canonical scratch path.
- After folding `.` and `..`, every target must stay inside the scratch folder. Targets may be missing.
- The runner replaces `{fixture}` in `context` and `request`. On Windows it uses `/` and no verbatim prefix.
- The runner removes `fixture` before it sends the input.
- Only symlink fixtures need Unix. The library vector tests run the other fixtures even without `ADLC_NEXT_BIN`.

### Retroactive mode

The rules are in [contract 6](../docs/contract.md#6-steps) and [contract 7.2](../docs/contract.md#72-for-the-agent).
These fields are specific to the vectors:

- `entry` uses local facts only.
- `owner.reviewPages` holds response lengths, not more review records.
- `owner.submittedOrder` orders reviews independently of their array order.
- Expected owner lists contain logins.
- `intent.expect.words` holds the sorted distinct cleaned words of the selected source. When no source qualifies, it
  holds the commit words if any, otherwise the pull request words.
- In base-proof vectors, a null exit without a timeout means a signal. The exception is when tests are not required.
  Then neither run is needed.
- Optional `runC` models the two Run C exports.
- Optional `noTestRan` on a run means that its output shows no sign that a test ran.

### Pull request feedback

The rules are in [contract 6](../docs/contract.md#6-steps). These fields are specific to the vectors:

- `host` holds the raw GitHub lists that the core read, and `recordedHead` is the head in `pull-request.json`.
- `expect.ids` lists the item ids in reply order. `expect.error` is the host refusal message instead.
- `expect.items` maps an item id to fields that the item must have. `textChars` is the length of `text` in
  characters.
- In the [reopen vectors](vectors/feedback/reopen.jsonl), `listing` is a `feedback` reply and `pick` holds the ids
  that the person names. `expect.ids` lists the picked ids in record order, and `expect.error` is the refusal code
  instead. `expect.messageExcludes` is text that the refusal message must not hold.
- In the [reopen page vectors](vectors/feedback/reopen-page.jsonl), `params` is the `params` of a `confirm` request of
  kind `reopen`. `expect.run` and `expect.items` are the accepted run and item ids, and `expect.error` is the refusal
  code instead.
- In the [reopen recovery vectors](vectors/feedback/reopen-recover.jsonl), a reopen signs its round and then fails a
  local write. `call` is the one call that follows. `expect.opened` says whether the run opened for the round, once.
  `expect.refusal` is the call's refusal code, and `expect.nextIncludes` is text that its next action holds.

### Gate verdicts

The rules are in [contract 10](../docs/contract.md#10-the-pull-request-gate). In these vectors, `expect.verdict` is
`pass` or `fail`, and `expect.finding` is text that a failing report holds.

- In the [review eval vectors](vectors/gate/review-eval.jsonl), a pull request changes team rules. `review` and
  `secondOpinion` are the eval outcomes on those two statements, in chain order, or `none` for no eval.
- In the [feedback round vectors](vectors/gate/feedback-round.jsonl), `rounds` is the number of feedback rounds.
  `lastRound` is how far the last round got: `certified`, `checked` (its steps but no certificate) or `signed` (only
  its `feedback-round` statement).

### Patch id

- Optional `headGitlink` adds an unchanged gitlink at that path in both compared heads.
- `exempt` still describes the path's pure name and mode rule.
- A head gitlink overrides `exempt` for both patch-id modes and for gate verification.
- In `patch-id-whitespace.*` vectors, `rewrite` differs from `change` only in whitespace, or not at all. Optional
  `moved` puts the rewrite on a base with one more unrelated commit. `same` says whether the subject patch ids match.

### Lint

The [common vectors](vectors/lint/common.jsonl) pin the type excludes of the run-data rule. They also pin YAML and plain
text, which the rule still selects. The rule's blind spots are in [contract 9.2](../docs/contract.md#92-a-statement).

### Statements

- `usageFixture` checks usage against a local evidence ref.
- The `statements.feedback-round*` vectors pin where a `feedback-round` statement may stand in the chain.
- `chainTip` is `closed` when the last statement is `certificate` or `minimal`, and `incomplete` otherwise
  ([contract 7.3](../docs/contract.md#73-modes-of-the-binary)). The `statements` reply always carries it.
- The vector for a `replaced:` entry checks the stored shape only. It does not run a replacement.
- [`run_passes_gate`](../crates/adlc-next/tests/it/run_passes_gate.rs) checks a real replacement in a statement.
- [`adlc-packs/tests/it/config.rs`](../crates/adlc-packs/tests/it/config.rs) checks replacement records with the portable
  `git --version` no-op.

## The rule

**A change to the contract ships with its vector change, in the same pull request**
([contract 15](../docs/contract.md#15-versions-and-tests)). A vector change that the contract does not back needs a
contract change too.
