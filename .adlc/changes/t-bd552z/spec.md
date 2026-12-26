# Choose where the spec shows at plan approval

## Intent

At plan approval, the owner now gets the plan in the chat, the spec file opening and the approval prompt, all at once. This is repeated and distracting. A new personal setting lets the owner choose what shows besides the prompt. The new default shows only the prompt.

## Done when

1. The settings list has a new setting, "📄 Spec at plan approval", with four choices: "Prompt only" (the default), "Chat", "Open file" and "Chat and file".
2. The owner can save each choice of the new setting, and a value that is not one of the four is refused.
3. When the harness shows the approval prompt, the plan text shows in the chat only for "Chat" or "Chat and file". The spec file opens only for "Open file" or "Chat and file".
4. When the harness shows no approval prompt, the plan text still shows in the chat for every choice. (added by the planning agent)

## Behavior choices

- The approval prompt does not change. It keeps its plan summary and its link to the full spec for every choice.
- For a later approval of the same run, "Open file" opens the file that lists the changes, as today.
- The same choice applies when a leader chat shows the approval for a child run.
- The OpenCode plugin option that turns off spec opening still turns it off, whatever the choice.

## Out of scope

- A team default for the setting in the repository settings.
- A change of the setting for one run only, in the owner's own words.
- New sections in the approval prompt, such as what is out of scope.

## Changed tests

- `crates/adlc-next/tests/cli/settings.rs`: the lists of keys, defaults, saved values and phases gain the new setting.
- `crates/adlc-next/tests/planning/plan_review.rs`: the approval form table gains rows per choice, and the approval packet snapshot loses the spec opening under the new default.
- `crates/adlc-next/tests/cli/claude_chat_approval.rs`: the chat route test gains a row with "Prompt only" and still expects the plan text in the chat.
- `crates/adlc-next/tests/owner/approval_signing.rs`: the prompt test expects the spec opening only when the choice asks for it.
- `crates/adlc-next/tests/owner/remote_run.rs`: the leader status test expects the spec opening only when the choice asks for it.
- `crates/adlc-conformance/tests/it/openchamber_approval.rs`: the test reads the spec path from the prompt link, or sets a choice that opens the file.
- `conformance/vectors/planning/leader-wait.jsonl`: the status approval case expects no spec opening under the new default, or sets a choice that opens it.

---

## Appendix

### Links

- [`crates/adlc-core/src/settings.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/settings.rs#L59-L97) (changes): the `Settings` struct gains the new field. Definitions at [L661-L683](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/settings.rs#L661-L683), groups at [L832-L878](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/settings.rs#L832-L878), summary and phase at [L1080-L1170](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/settings.rs#L1080-L1170), the refusal text at [L1423](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/settings.rs#L1423-L1423), parsing near [L1800-L1840](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/settings.rs#L1800-L1840).
- [`crates/adlc-core/src/engine/packet.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/engine/packet.rs#L1262-L1283) (changes): sets `approvalPrompt` and `openSpec`.
- [`crates/adlc-core/src/engine/leader_wait.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/engine/leader_wait.rs#L438-L446) (changes): the leader status reply sets `openSpec`.
- [`crates/adlc-core/src/planning.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/planning.rs#L594-L594) (matters): the static `plan-approval` instruction; reply text and notices at [L1460-L1552](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/planning.rs#L1460-L1552).
- [`crates/adlc-core/src/approval_request.rs`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/approval_request.rs#L21-L140) (unchanged): the prompt question and the file to open.
- [`crates/adlc-core/src/dashboard/web/app.js`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/crates/adlc-core/src/dashboard/web/app.js#L2323-L2323) (changes): the P1 phase key list.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/docs/contract.md?plain=1#L13312-L13324) (changes): plan approval in the chat; also [`openSpec`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/docs/contract.md?plain=1#L18944-L18954), [the reply text](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/docs/contract.md?plain=1#L18993-L19022) and [more personal keys](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/docs/contract.md?plain=1#L34186-L34252).
- [`docs/configuration.md`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/docs/configuration.md?plain=1#L630-L635) (changes): the personal settings table.
- [`adapters/opencode/README.md`](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/adapters/opencode/README.md?plain=1#L49-L53) (changes): the plan approval summary and the `openSpec` option row at [L114](https://github.com/mentimeter/adlc-next/blob/e2fac34f7bd552d7bac0268d6067f03dc3a74a74/adapters/opencode/README.md?plain=1#L114-L114).

### Changes

- `crates/adlc-core/src/settings.rs`: add the personal key `planReview.showSpec` with values `off`, `chat`, `file`, `both`, default `off`. Labels: `Prompt only`, `Chat`, `Open file`, `Chat and file`. Meaning: "When a plan waits for your approval, where else should the spec show? The approval prompt always holds a summary and a link to the full spec." Group `planning`, phase `plan-approval`, tags such as `spec`, `approval`, `chat`, `open`, `file`, `editor`. Add it to the refusal text. `Check 1`, `Check 2`.
- `crates/adlc-core/src/engine/packet.rs`: when `approvalPrompt` is set, read the personal value. Leave out `openSpec` unless the value is `file` or `both`. Unless it is `chat` or `both`, replace the instruction's first sentence so the agent posts no plan text before the prompt. `Check 3`, `Check 4`.
- `crates/adlc-core/src/engine/leader_wait.rs`: the same rule for the leader status reply. `Check 3`.
- `crates/adlc-core/src/dashboard/web/app.js`: add the key to the P1 phase list. No check: a view list.
- `docs/contract.md`, `docs/configuration.md`, `adapters/opencode/README.md`: describe the setting and when the chat text and the file show. No check: docs.

### Implementation choices

- The core holds the rule; the OpenCode plugin is unchanged and only acts on `openSpec` when present.
- Without `approvalPrompt`, the packet keeps today's instruction and the setting has no effect.

### Test plan

- Test: `crates/adlc-next/tests/cli/settings.rs`: rows for the key list, default, round trip and phase.
- Test: `crates/adlc-next/tests/planning/plan_review.rs`: rows in `approval_packet_has_one_form_for_the_reported_capabilities` for each value, with and without `approvalPrompt`, asserting `openSpec` and the instruction's first sentence.
- Unchanged: the prompt text does not change.
  - `crates/adlc-core/src/approval_request.rs`
- Unchanged: `adapters/opencode/test/confirmation-forward.test.mjs`: the plugin still opens a path only when `openSpec` is present and its option allows it.
- Unchanged: `adapters/opencode/test/session-capabilities.test.mjs`: the plugin still reports the same capabilities.
- Unchanged: review packets are not the plan approval packet.
  - `crates/adlc-next/tests/review/review.rs`
  - `crates/adlc-review/tests/it/binary_files.rs`
  - `crates/adlc-review/tests/it/external_packs.rs`
  - `crates/adlc-review/tests/it/harness.rs`
  - `crates/adlc-review/tests/it/round.rs`
  - `crates/adlc-review/tests/it/scrub.rs`
  - `crates/adlc-review/tests/it/team_rules.rs`
  - `crates/adlc-review/tests/support/lint_packet.rs`

### Checks

Check 1: `cargo nextest run -p adlc-next settings::settings_lists_all_defaults_and_matching_questions`
Check 2: `cargo nextest run -p adlc-next settings::new_personal_settings_round_trip_and_refuse_invalid_values`
Check 3: `cargo nextest run -p adlc-next plan_review::approval_packet_has_one_form_for_the_reported_capabilities`
Check 4: `cargo nextest run -p adlc-next claude_chat_approval::the_trusted_base_chat_route_leads_the_packet_and_signs_as_chat`
