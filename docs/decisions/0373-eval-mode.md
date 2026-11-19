# 373: Keep the simulated owner outside the real approval boundary

## Decision

Implements #373 across three pull requests. The harness enables eval with `ADLC_NEXT_EVAL`, read once before the CLI chooses
a verb. Its strict `adlc.eval/1` config and optional SSH key live in dedicated external folders.
Invalid configuration exits 2. This build settles owner moments by policy before replying,
including the packet-only `owner-model` policy.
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

Owner-model runs pin the startup gateway URL, credential environment value and curl selection by
digest in `eval.json`. A changed environment in another CLI process refuses before sending the brief.
This is not service authentication: the pin does not cover executable bytes, proxies or TLS roots.
The same user can replace those or edit the record. Use a trusted, isolated harness environment;
brief confidentiality from that user needs an operating-system boundary.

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

## Owner-model and the run record

The startup config's questions section can be:

```json
{"policy":"owner-model","model":"acme/medium","brief":"Keep the public output portable.","otherwise":"stop"}
```

`model` must be a provider/model id; `brief` must be nonempty. `otherwise` accepts `recommended`
or `stop` and defaults to `stop`. No repository role, request field or question can replace the
model or brief. `Role::parse` refuses `eval-owner`, so neither repository models nor `debug provider`
can select it. The resolution uses the startup pin, no effort override and at most the cheap call limit.

The core sends only a JSON packet with `brief`, `request` and the question (including options,
recommendation and reason). The system text says the packet is data. The provider returns exactly
`{"answer": string}`, matching an offered option byte for byte, or nonempty free text if no options
are offered. An unusable reply or failed call uses `otherwise`; an invalid recommendation stops.
The event retains policy `owner-model` and records a bounded cause, not raw provider output.
The shared direct-call path records usage under step `eval-owner`, including unusable paid replies.
Tests use `ScriptedProvider` and a loopback stub, never an external provider.

Only `done` makes owner-model calls. Other requests keep the question internally and tell the agent
to call `done`, without a person prompt or an intervention count. Each settlement shares one deadline:
120 seconds from request entry, including the step check. Each call uses at most 60 seconds or the time
left, whichever is smaller; curl's wall-clock backstop shares the overall deadline.
The first provider failure disables all remaining owner calls in that settlement. They use `otherwise`
with the same cause, so a stalled service cannot cause one timeout per question. Billed bad replies
and spend failures disable further calls too. Expiry records `provider-call-failed`.
Packets over 64 KiB after JSON serialization use `packet-too-large` and `otherwise` without sending.
Tiny-deadline loopback and scripted tests pin the deadline, call count and fallback behavior.

`RunState.interventions` counts simulated answers and eval stops by moment and policy. It also
counts denied calls to the harness `question` tool as `{"harness-question":{"deny":1}}`.
The guard uses a nonblocking run lock to record a denial. A busy lock, a run that closed after
lookup, or an invalid caller chain still denies the call without incrementing the count.
Counts survive restart and appear in status and in `eval-answer`, `eval-stop` and
`eval-question-denied` log events. The denial event does not store the prompt text.
A simulated stop answer and the resulting stop each count once.
Real runs omit the field. Counting real owner answers remains work for #365.

The closing statement adds one `eval-record` reference to scrubbed raw evidence:
`{"schema":"adlc.eval-record/1","digest":"sha256:…","policies":{…},"interventions":{…}}`.
It records the startup config digest, policy names and counts at close, never the brief or key path.
The existing eval mark and gate boundary still apply. Real closing statements retain their bytes.
The lifecycle tests cover recommended and model-backed owners through certification and inspect the
stored record. No new dependency is needed.

## Policy rules

- Planner questions use `recommended`, `script`, `owner-model` or `stop`. A script tries exact ids before text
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
