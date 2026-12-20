# Put the request first in the start and hand-off texts

## Intent

The first message of a run is mostly instructions to the agent, so the owner's request is hard to find. Put the request first, and move the repeated instructions into the tool's field descriptions, as [issue 2291](https://github.com/mentimeter/adlc-next/issues/2291) plans.

## Done when

1. The `/adlc-next` text with a request is the request, unchanged, then one call line. It has no settings list and no context hint.
2. A run started from that text still records the owner's request word for word.
3. The OpenCode settings field lists every run setting and its values. A test fails when one is missing.
4. A setting change in the owner's words still applies at start, over OpenCode and over Claude Code.
5. Every hand-off message starts with the request, unchanged: new work, a carried branch, a pull request branch, an OpenChamber move, a failed move, a fresh start with setup lines, and Claude Code.
6. A request that holds its own `---` line reaches the new run whole.
7. Carried fields reach the next start with their values unchanged, written after the request.
8. Attached-file paths stay part of the request, and the new run records them.
9. A multi-line request still goes on a command line, quoted. A request with a control character still falls back to "send /adlc-next there".
10. The contract describes the new texts in its sections on new work in a worktree, the command reply, and settings for one run.

## Behavior choices

- The owner chose "Keep /adlc-next": a command line that opens a new session stays `/adlc-next <request>`, as the issue's failed-move example shows. Only a fresh start with setup lines uses the new message shape there.
- Claude Code hand-off texts end with a command or a message for the owner, so carried fields are not added to them, as today.
- The settings-list test sits with the core's tests, because the core holds the list of settings.
- The texts with no request, the long-chat text and the retroactive text only lose their last sentence.

## Out of scope

- The Claude Code `/adlc-next` command file. It does not use the core's text.
- Carried fields on command lines. They do not carry them today.

## Changed tests

- `crates/adlc-core/tests/it/adapter_ops.rs`: checks the new `/adlc-next` text shape.
- `crates/adlc-core/tests/it/worktree.rs`: hand-off texts end with the call line, not the request; the carried fields and the failed-move message are read from the new shape.
- `crates/adlc-core/tests/it/merged_branch.rs`: the hand-off text no longer ends with the request.

---

## Appendix

### Links

- [`crates/adlc-core/src/engine/adapter.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/engine/adapter.rs#L47-L98): `START_RETROACTIVE`, `command_text` and `keep_start_fields`. Changes.
- [`crates/adlc-core/src/start_context.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/start_context.rs#L15-L16): `HINT`. Removed.
- [`crates/adlc-core/src/run_settings.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/run_settings.rs#L504-L514): `guide()`. Stays, for the Claude Code schema only.
- [`adapters/opencode/undo.mjs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/adapters/opencode/undo.mjs#L690-L711): `overrides` and `context` descriptions. Changes.
- [`crates/adlc-core/src/claude_mcp.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/claude_mcp.rs#L45-L45): `context` description. Changes.
- [`crates/adlc-core/src/worktree.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/worktree.rs#L100-L110): `HandOff::prompt`. Changes.
- [`crates/adlc-core/src/worktree.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/worktree.rs#L1331-L1553): `start_there`, `fresh_start_setup`, `new_session_text`, `hand_off_text`, `pr_hand_off_text`, `claude_code_steps`, `pr_move_text`, `move_text`. Changes.
- [`crates/adlc-core/src/handoff_files.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/handoff_files.rs#L75-L84): `HandOffFiles::note`. Changes.
- [`crates/adlc-core/src/engine/start.rs`](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/crates/adlc-core/src/engine/start.rs#L640-L687): the hand-off that calls `keep_start_fields`. Read; may change only to pass the new text.
- [`docs/contract.md` §7.1](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/docs/contract.md?plain=1#L9809-L9814) and [the reply](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/docs/contract.md?plain=1#L9964-L9998): changes.
- [`docs/contract.md` §8](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/docs/contract.md?plain=1#L16878-L16896), "The `command` reply": changes.
- [`docs/contract.md` §12](https://github.com/mentimeter/adlc-next/blob/da0c58ec48e512c8142ec279ad9ca4cf87f9c1a7/docs/contract.md?plain=1#L27058-L27060), "Settings for one run": changes.

### Changes

- `crates/adlc-core/src/engine/adapter.rs`: `command_text` returns the request, a blank line and `Call adlc_next with action start and the request above.`. The empty-argument, `--handoff` and `START_RETROACTIVE` texts drop "Then follow each packet and relay questions word for word.". `keep_start_fields` appends `Pass these fields to that start too, exactly as this JSON gives them: <json>` to the last line when that line is the start call line, and leaves other texts alone. No `strip_suffix(request)`. Check 1, Check 7.
- `crates/adlc-core/src/start_context.rs`: remove `HINT`. Check 1.
- `adapters/opencode/undo.mjs`: the `overrides` description lists each key with its values, and keeps the sentences on `normal`, no confirmation and the hold release. The `context` description adds "…even with a request such as go. Never change the request to hold it.". Check 3.
- `crates/adlc-core/src/claude_mcp.rs`: the same `context` sentence. No check: description text only; Check 4 covers the schema still working.
- `crates/adlc-core/src/worktree.rs`: one shared message builder: request, blank line, `---`, setup lines from `fresh_start_setup`, then `Call adlc_next with action start. The request is all the text above the last line ---, word for word.`. Agent-only texts end with `Message:`, a blank line and that message; their steps say "act on the message after the line `Message:`". `new_session_text` uses `Message:` in place of `Prompt for the new session:`. `HandOff::prompt` uses the shared message for a fresh start and `/adlc-next <request>` otherwise. The empty-request text stays "Ask the owner for the next request.". Check 5, Check 6, Check 9.
- `crates/adlc-core/src/handoff_files.rs`: `note` says to add a pasted-content path "at the end of the request, above the line ---". Check 8.
- `docs/contract.md`: §7.1 describes the message shape, the `---` boundary and the `Message:` line; §8 says the text is the request and one call line, and the `context` field description asks for context; §12 says the `overrides` field description lists the keys and values. No check: docs only; Check 10 records it in the pull request description.

### Implementation choices

- The `---` boundary is the last line that is exactly `---`. Text after it holds only setup lines, the call line and the carried JSON, so a request's own `---` line stays above it.
- The settings test compares the OpenCode tool schema, read through the existing `tool-schema` drive, with the keys and values that `adlc_core::claude_mcp::tool()` lists from `run_settings::guide()`. `KEYS` stays private.

### Test plan

- Test: `crates/adlc-core/tests/it/opencode_adapter.rs`: new `opencode_overrides_list_every_run_setting`. It reads the OpenCode `overrides` description and fails when a key or a value from the core's list is missing.
- Test: `crates/adlc-core/tests/it/worktree.rs`: new `hand_off_messages_put_the_request_first`, one table with a row each for new work, a carried branch, a pull request branch, an OpenChamber move, a failed move with a new session, a fresh start from a merged branch with setup lines, and Claude Code. Each row checks that the message after `Message:` (or the paste message) starts with the request, unchanged, and ends with the call line.
- Test: `crates/adlc-core/tests/it/worktree.rs`: new `a_request_with_its_own_rule_line_reaches_the_new_run`. It hands off a request with its own `---` line, takes the text above the last `---` line of the message, starts there, and checks that `request.txt` holds the whole request.
- Test: `crates/adlc-core/tests/it/worktree.rs`: new `attached_files_stay_in_the_request_of_the_new_run`. It hands off a request that names a data file, starts the new run from the message, and checks that its `request.txt` lists the copied path.
- Unchanged: they already cover the retained behavior, or they call helpers and constants that the plan does not change:
  - `crates/adlc-core/tests/it/run_settings.rs`
  - `crates/adlc-core/tests/it/claude_code_mcp_protocol.rs`
  - `crates/adlc-core/src/worktree.rs`
  - `crates/adlc-core/tests/it/legacy_relation_budget.rs`
  - `crates/adlc-core/tests/it/build_steps.rs`
  - `crates/adlc-core/tests/it/run_passes_gate.rs`
  - `crates/adlc-core/src/claude_code/tests.rs`
  - `crates/adlc-paths/tests/it/tools.rs`
  - `crates/adlc-core/tests/it/main.rs`
- Unchanged: `crates/adlc-core/tests/it/retroactive.rs`: it compares the reply with `START_RETROACTIVE` itself, and still finds the start context hint in it.
- Unchanged: `crates/adlc-core/tests/it/opencode_adapter.rs`: its existing tests compare the reply with `command_text` itself and check only that it holds the request and the start call. The new test is added beside them. They need Node, which CI installs.

### Checks

Check 1: `cargo nextest run -p adlc-core command_text_with_arguments_starts_a_run`
Check 2: `cargo nextest run -p adlc-core opencode_command_preserves_request_over_a_paraphrase`
Check 3: `cargo nextest run -p adlc-core opencode_overrides_list_every_run_setting`
Check 4: `cargo nextest run -p adlc-core owner_words_change_settings_for_one_run the_server_answers_initialize_list_and_call_as_the_spec_says`
Check 5: `cargo nextest run -p adlc-core hand_off_messages_put_the_request_first`
Check 6: `cargo nextest run -p adlc-core a_request_with_its_own_rule_line_reaches_the_new_run`
Check 7: `cargo nextest run -p adlc-core the_command_reply_hands_the_request_to_the_worktree`
Check 8: `cargo nextest run -p adlc-core attached_files_stay_in_the_request_of_the_new_run`
Check 9: `cargo nextest run -p adlc-core the_command_carries_the_request_in_one_quoted_word`
Check 10: pull-request: the contract sections §7.1 New work in a worktree, §8 The command reply and §12 Settings for one run, as changed by this pull request
