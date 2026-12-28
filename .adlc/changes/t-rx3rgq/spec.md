# Remove the adlc-next-user-config skill

## Intent

The `adlc-next-user-config` skill lets an agent change a person's settings in chat. The web dashboard already has a settings page, and it is a far better medium for this. So `adlc-next` stops installing the skill. There is no linked issue.

## Done when

1. Setting up Claude Code no longer installs the `adlc-next-user-config` skill. The other skills and hooks install as before.
2. Setting up OpenCode no longer installs the `adlc-next-user-config` skill. The other skills and the plugin install as before.
3. When doctor runs on a machine that has the skill from an earlier version, it deletes that skill. This is true for Claude Code and for OpenCode. (added by the planning agent)
4. Uninstall still removes every skill folder that `adlc-next` installed, including an old `adlc-next-user-config` folder, and keeps the binary.
5. Typing "/adlc-next settings" is no longer a special command. Like any other text, it starts a new run with the request "settings".

## Behavior choices

- Delete the old copy: setup and doctor delete the old skill folder when it holds only the skill.
- Drop the special reply: the one-line reply for "settings" goes, and the text counts as a request.
- No new test: the changed tests cover each outcome.

## Out of scope

- The `adlc-next settings` command, its JSON output and its `set` and `unset` forms stay as they are. The dashboard settings page uses the same settings.
- The dashboard itself does not change.
- A folder that holds files other than the old skill stays, as removal does for the other skills now.

## Changed tests

- `crates/adlc-next/tests/cli/claude_code_lifecycle.rs`: setup no longer writes the skill, so its read of the skill file goes.
- `crates/adlc-next/tests/cli/claude_code_setup.rs`: doctor now deletes an old skill instead of putting it back.
- `crates/adlc-next/tests/cli/doctor.rs`: the test that doctor installs and refreshes the skill becomes a test that doctor deletes an old copy.
- `crates/adlc-next/tests/cli/opencode_lifecycle.rs`: the list of managed files loses the skill.
- `crates/adlc-next/tests/cli/opencode_adapter.rs`: the test of the special "settings" reply goes, because the reply goes.
- `crates/adlc-next/tests/cli/adapter_ops.rs`: "settings" now starts a run like other text.

---

## Appendix

### Links

- [`crates/adlc/src/claude_install.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/claude_install.rs#L1-L51): changes. The module comment, `SETTINGS_SKILL_FILE`, `SKILL_FILES` and `OWNED_DIRS` name the skill.
- [`crates/adlc/src/claude_install.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/claude_install.rs#L536-L560): changes. `enable_with` builds the skill list and removes the legacy command file.
- [`crates/adlc/src/claude_install.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/claude_install.rs#L722-L733): stays. Removal tries to delete the old skill folder when it is empty.
- [`crates/adlc/src/doctor.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/doctor.rs#L1994-L2039): removed. `settings_skill` and `install_settings_skill`.
- [`crates/adlc/src/doctor.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/doctor.rs#L2116-L2129): changes. `install_integration` installs the skill and prints `settings-skill:`.
- [`crates/adlc/src/doctor.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/doctor.rs#L2163-L2181): changes. `INTEGRATION_FILES` and `INTEGRATION_DIRS`.
- [`crates/adlc/src/doctor.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/doctor.rs#L2251-L2263): changes. `check_integration_paths_with` lists the folder.
- [`crates/adlc/src/doctor.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/doctor.rs#L2408-L2416): changes. `setup_opencode` installs the skill.
- [`crates/adlc/src/doctor_view.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/doctor_view.rs#L28-L29): changes. The `settings-skill` label goes.
- [`crates/adlc/src/settings.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/settings.rs#L1193-L1194): changes. The comment names the skill.
- [`crates/adlc/src/engine/adapter.rs`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/crates/adlc/src/engine/adapter.rs#L831-L837): removed. The special `settings` command reply.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/docs/contract.md?plain=1#L11905-L11921): changes. The OpenCode and Claude Code install lists.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/docs/contract.md?plain=1#L13247): removed. The `/adlc-next settings` row.
- [`docs/contract.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/docs/contract.md?plain=1#L13633-L13660): changes. "The settings skill" and "The settings flow" paragraphs.
- [`docs/configuration.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/docs/configuration.md?plain=1#L656-L657): removed. The paragraph about the skill.
- [`docs/getting-started.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/docs/getting-started.md?plain=1#L239-L240): changes. The Claude Code skill list.
- [`adapters/claude-code/README.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/adapters/claude-code/README.md?plain=1#L23): removed. The table row.
- [`adapters/opencode/README.md`](https://github.com/mentimeter/adlc-next/blob/13e1ad4400ced063e7d92f718edbc054e95dbb3b/adapters/opencode/README.md?plain=1#L21): removed. The table row.

### Changes

- `crates/adlc/src/claude_install.rs`: drop the skill from the files that setup writes. Add a legacy skill path that setup and doctor delete, like `LEGACY_COMMAND_FILE`, then remove its folder when empty. Keep the folder in the removal list and the path checks. Check 1, Check 3, Check 4.
- `crates/adlc/src/doctor.rs`: delete `settings_skill` and `install_settings_skill`. Doctor and `setup_opencode` delete the old skill file and its empty folder, and doctor prints one line when it did. Removal still covers the old folder. Check 2, Check 3, Check 4.
- `crates/adlc/src/doctor_view.rs`: replace the `settings-skill` label with the new line's label, if any. Check 3.
- `crates/adlc/src/engine/adapter.rs`: remove the `settings` match arm, so the text falls through to `new_request_reply`. Check 5.
- `crates/adlc/src/settings.rs`: reword the comment. No check: comment only.
- Docs and adapter READMEs: remove the skill from install lists and tables. Remove the settings skill and flow paragraphs from the contract. Remove the `/adlc-next settings` row. No check: docs only.

### Implementation choices

- The old skill path counts as a managed path, so a link or a wrong file type there is refused or removed as for the other skills.
- Keep this cleanup at least through 2027-06-30, as the contract says for the old command file.

### Test plan

- Test: `crates/adlc-next/tests/cli/claude_code_lifecycle.rs`
- Test: `crates/adlc-next/tests/cli/claude_code_setup.rs`
- Test: `crates/adlc-next/tests/cli/doctor.rs`
- Test: `crates/adlc-next/tests/cli/opencode_lifecycle.rs`
- Test: `crates/adlc-next/tests/cli/opencode_adapter.rs`
- Test: `crates/adlc-next/tests/cli/adapter_ops.rs`
- In `doctor.rs`, rename `doctor_installs_and_refreshes_the_settings_skill` to `doctor_removes_the_old_settings_skill`. It plants an old skill file and checks that doctor deletes it and its folder.
- In `opencode_adapter.rs`, delete `settings_command_points_to_the_skill_without_starting_a_run`.
- In `adapter_ops.rs`, `command_text_with_arguments_starts_a_run` checks that "settings" gets the same start reply as other text, through `command_text`.
- Unchanged: they name the adapter or its hook settings, not the skill or the settings reply.
  - `crates/adlc-next/tests/build/build_steps.rs`
  - `crates/adlc-next/tests/passes_gate/run_passes_gate.rs`
  - `crates/adlc-next/tests/retroactive/retroactive.rs`
  - `crates/adlc/src/claude_code/tests.rs`
- Unchanged: `crates/adlc-next/tests/cli/main.rs`: it only declares the `opencode_adapter` module.
- Unchanged: `crates/adlc-paths/tests/it/tools.rs`: its `command_text` is another tool, and the plan does not change `command_text`.
- CI runs `cargo fmt` and `cargo clippy -- -D warnings`.

### Checks

Check 1: `cargo nextest run -p adlc-next setup_merges_with_the_users_hooks_and_disable_restores_them`
Check 2: `cargo nextest run -p adlc-next disable_is_idempotent_doctor_respects_it_and_setup_restores_integration`
Check 3: `cargo nextest run -p adlc-next doctor_removes_the_old_settings_skill doctor_refreshes_the_recorded_harnesses_and_disable_keeps_them_off`
Check 4: `cargo nextest run -p adlc-next nonterminal_uninstall_removes_only_integration_and_keeps_binary`
Check 5: `cargo nextest run -p adlc-next command_text_with_arguments_starts_a_run`
