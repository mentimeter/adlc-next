# 373: Keep the simulated owner outside the real approval boundary

## Decision

Part of #373, PRs 1 and 2. The harness enables eval with `ADLC_NEXT_EVAL`, read once before the CLI chooses
a verb. Its strict `adlc.eval/1` config and optional SSH key live in dedicated external folders.
Invalid configuration exits 2. Unsupported policies refuse at load, not midway through a run.
This build settles owner moments by policy before replying. Only `owner-model` remains refused at load.
Eval runs ignore the personal away setting and replace the personal pull-request setting with the eval policy.

## Two layers

The hard boundary is marked evidence, independent of the tool guard. Every statement of an eval run
has `eval: true`; real statements omit the field. Append and chain validation refuse crossing this
line. An eval signer uses only the eval key, or no key, and always uses the eval identity and actor.
Neither host verification nor a matching email domain can turn it into `certified`.
Warn and enforce gates refuse eval unless the caller explicitly supplies `--allow-eval`.
Old readers refuse the unknown canonical field.

The second layer is the best-effort guard. It blocks commands naming the switch and tool calls naming
the config or key folders, even without an open run. It is not an operating-system sandbox.

## Threat paths

| Path | Boundary | Named test |
|---|---|---|
| Verb, serve op or request field | No enabling endpoint; start ignores `eval` | `start_ignores_an_eval_request_field` |
| Personal settings or repository config | No eval setting | `settings_and_repository_config_have_no_eval_key` |
| Assign, export, unset, shell, inline code or PowerShell | Deny command text naming the variable, with or without a run | `guard_denies_commands_that_name_the_eval_variable` |
| Eval process against a real run, or the reverse | Frozen run mode must agree with the process | `eval_process_refuses_a_real_run`, `real_process_refuses_an_eval_run` |
| Flip saved mode | State and eval record must agree; chain remains independently marked | `start_records_eval_and_it_never_changes`, `mixed_eval_chain_is_refused` |
| Read or replace config or key | External regular files; whole folders guarded; config digest pinned | `config_inside_the_repository_is_refused`, `guard_denies_reads_and_writes_of_the_eval_folder`, `changed_eval_config_refuses_to_resume` |
| Approve endpoint | Person endpoints refuse eval; only engine policy approves | `approve_and_approve_chat_refuse_in_eval_mode`, `answer_cannot_approve_in_eval_mode` |
| Forge an eval approval in a real run | Real approval requires person actor and a real chain | `real_run_refuses_a_forged_eval_approval` |
| Submit an owner answer in eval | Engine policy settles questions; answer refuses | `agent_answer_is_refused_in_an_eval_run` |
| Present eval evidence to a gate | Refuse in warn and enforce without explicit opt-in | `verify_refuses_an_eval_chain_in_warn_and_enforce`, `gate_refuses_an_eval_certificate` |

The [engine tests](../../crates/adlc-core/tests/eval.rs),
[evidence tests](../../crates/adlc-evidence/tests/eval.rs) and conformance vectors implement these checks.
Real statements keep their stored bytes. Existing assertions and vectors remain in place.

## Stop, rather than wait

Stopping clears questions and records `stopped: {by, moment, policy, question, reason}` in terminal
state. Status exposes it, and the log records `eval-stop`. Unknown owner questions stop with
`no-policy`. The harness does not need a person to dismiss a waiting prompt.

## Limits

The agent shell inherits the harness environment. A CLI started there is an eval process and can act
only on eval runs. The core and agent share a user; a pre-existing script or earlier process can read
the key or edit saved state. It can forge an eval chain, not make marked evidence acceptable to an
unmodified real gate. The script-file limit vector records this honestly.

An eval harness needs its own deadline for agents that stop calling the core, and its own checks of
the final tree. Never add `--allow-eval` to a repository gate workflow. A stronger key boundary needs
a sandbox or a separate operating-system user, outside this change.
A refusal that does not count as a try never reaches a handover either. The harness must enforce its
own time limit and read the end of a run from `status` (`finished` or `stopped`, with its stop record).

## Review corrections

- Eval verification now has its own `Eval` verdict, never a production pass or a passing status comment.
  A full-gate caller needs both `--allow-eval` and `gate.allowEval: true` on the trusted base.
  The default refuses the flag; changes in the pull request cannot enable it.
- Before this correction, eval signatures were unchecked. A configured key is now pinned by its
  file digest and derived public key in `eval.json`. Approval lookup, run operations and chain
  verification check SSH signatures against the process's derived key. The signer never takes
  a key path from saved run data. Old signed records need a new run.
- An eval approval is accepted only under the `approve` policy and must cover the plan.
  A chain with no approval is refused even when it is minimal.
- Folder checking is lexical, not a sandbox. File content is not a path. The variable check uses
  unquoted shell words, while folder quote splits, globs, `~`, inherited `cd` targets and relative
  reads remain documented by `tool-before.limit-eval-*` vectors.
- The plan's real-state omission rule has an explicit exception: real stopped runs store
  `stopped` with `by: owner`. Open and finished real runs still omit it. A person stops an eval run
  in a terminal with `ADLC_NEXT_EVAL` set to the original config.
- The allowed-signers file for the derived key lives in the system temp folder while the process runs.
  The same user can edit it and so sign eval approvals without the key. This stays inside the
  same-user limit above: the result is still marked eval and never certified.
- The full gate does not check eval signatures; it has no eval key. With `gate.allowEval: true` it
  reports `Eval`, never a pass. Only `verify --chain` in the original eval environment checks them.
- A refused or failed eval chain still replaces the status comment, so an earlier pass never stays.

## Remaining work

PR 3 adds owner-model calls, intervention counts and the closing eval record.
No new dependency is needed for this boundary.

## Policy rules

- Planner questions use `recommended`, `script` or `stop`. A script tries exact ids before text
  patterns, with the first match of each kind winning. `contains` ignores case. A missing match
  or an answer outside the options uses `otherwise: recommended | stop` (default `stop`).
  A missing or invalid recommendation stops rather than inventing an answer.
- Handover `retry` grants at most `retries` (0–10) answers per step, counted from saved eval
  answers across restarts. It selects `retry`, or `another round` at a review rounds limit.
  Stop-only handovers and exhausted budgets stop terminally.
- `notRun` supports `continue | stop`. `designLoop` parses and maps `accept | stop`, but there is
  no design-loop step yet. Unknown owner questions and `pull-request-merged` always stop with `no-policy`.
- `pullRequest: hold` ends after the certificate; `open` keeps the pull-request step.
  Both override the personal setting. Neither merges.
- Simulated answers use the shared answer path with `by: eval`, including sealed ticket decisions.
  A scripted existing-work intent answer keeps that source too; a scripted `stop` is an eval stop.
  Each logs `eval-answer` with time, moment, policy, question and answer. Replies name the answers
  in `notice`. Approval retains its engine-only signing path.
- Settlement follows newly exposed questions, up to 128 answers per request. Hitting that bound
  stops the run; it never leaves a question waiting for a person.
- After settlement, successful operations rebuild their packet or status from the settled state.
  Their own notices survive, merged with the current eval notice, not the pre-settlement eval notice.
  A refused `done` keeps its code, message and next action, gaining eval fields and the eval-stopped
  instruction on a stop. The log holds that final reply.
  A settlement error becomes a terminal eval stop with `by: eval`, `policy: error` and the refusal
  as its reason, so partial progress is saved rather than retried forever.
  A `config` refusal accompanied by settlement saves the settled state too; it does not roll back
  an answered or stopped owner moment.

The [policy tests](../../crates/adlc-core/tests/eval.rs) cover each policy and terminal stops.
The [serve lifecycle](../../crates/adlc-core/tests/full_lifecycle.rs) raises `unclear-request`, asks
a planner question, approves the plan and retries a handover before reaching the certificate
without a person. Chain verification refuses it unless the caller opts in with `--allow-eval`.
