//! The contract states how enable, disable and uninstall change the Claude Code settings.
use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_states_the_claude_code_lifecycle_rules() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("#### Disable, enable or uninstall").unwrap();
    let end = contract.find("#### Update the core").unwrap();
    let section = &contract[start..end];
    for text in [
        "except `enable --project`",
        "`adlc-next/hook.mjs`,\n`adlc-next/binary.json` and `commands/adlc-next.md`",
        "`binary.json` holds the absolute path of the running\ncore",
        "A hook entry is the adapter's when its command is exactly a command of",
        "Every other key, hook group and hook entry stays.",
        "A second\n  enable changes nothing.",
        "is refused and stays as it is.",
        "the old text goes to `<file>.adlc-next.bak` next to the file, with the same permissions.",
        "Restart Claude Code after a change to its hooks.",
    ] {
        assert!(
            section.contains(text),
            "The lifecycle section must say {text}"
        );
    }
}

#[test]
fn contract_states_enable_only() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("#### Disable, enable or uninstall").unwrap();
    let end = contract.find("#### Update the core").unwrap();
    let section = &contract[start..end];
    for text in [
        "`enable --only claude-code|opencode`",
        "and so is `--only opencode` with\n`--project`",
        "| `enable --only claude-code` | Does the Claude Code part only, and creates the Claude Code folder",
        "Prints `opencode: skipped (--only claude-code)`.",
        "| `enable --only opencode` | Does the OpenCode part only",
        "Prints `claude-code: skipped (--only opencode)`.",
    ] {
        assert!(
            section.contains(text),
            "The lifecycle section must say {text}"
        );
    }
}

#[test]
fn contract_states_the_harness_and_session_lines_of_doctor() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("#### The Claude Code adapter").unwrap();
    let end = contract.find("#### Chat approval").unwrap();
    let section = &contract[start..end];
    for text in [
        "| `harness: claude-code (CLAUDECODE is set)` |",
        "| `harness: none detected (…)` |",
        "The current session is `ADLC_NEXT_SESSION`, or `CLAUDE_CODE_SESSION_ID` when that is unset.",
        "- `claude-code-session: ok (session `<id>`)`",
        "doctor never writes a record.",
        "An `ok` reply gets `harnessUnknown`, an object with `reason` and `next`.",
        "The `agent` entry of `dispatch.unmapped`, when there is one, takes the same `reason` and `next`.",
        "`harnessUnknown` only inform.",
        "So no gate, guard, grant, eval check or\nstep decision reads these variables",
    ] {
        assert!(
            section.contains(text),
            "The Claude Code adapter section must say {text}"
        );
    }
}
