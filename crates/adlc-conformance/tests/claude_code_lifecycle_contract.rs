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
fn contract_states_the_session_model_source_under_claude_code() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("##### The session model under Claude Code")
        .unwrap();
    let end = start
        + contract[start..]
            .find("The agent calls the agent verbs")
            .unwrap();
    let section = &contract[start..end];
    for text in [
        "The `session-start` hook keeps `transcript_path` in the session-start record of the session.",
        "1. `ADLC_NEXT_HARNESS_MODEL`, which the hook sets from the hook input's `model`.",
        "2. The transcript that the session-start record of the calling session names.",
        "The `adlc_next` tool's `start` and `next` set `sessionModel` from the transcript only.",
        "When no source gives a model, `harness` has no `sessionModel`. The run records the model as unknown",
        "| Path | Absolute, with no `.` or `..` part, and `<folder>/projects/<project>/<session_id>.jsonl`. The real path, after links, has the same shape. |",
        "| Session of an entry | Each entry of `type` `user` or `assistant` has `sessionId` equal to the session id. |",
        "The session model is the model of the last main-thread `assistant` entry.",
        "So the session model is a note only. No gate, guard,\n  review, grant or step decision reads it.",
    ] {
        assert!(
            section.contains(text),
            "The session model section must say {text}"
        );
    }
    let doctor_start = contract.find("#### The Claude Code adapter").unwrap();
    let doctor_end = contract.find("#### Chat approval").unwrap();
    let doctor = &contract[doctor_start..doctor_end];
    for text in [
        "- `claude-code-model: ok (`<model>`, from the session transcript)` when the transcript gives the model.",
        "It says that a run records the session model as unknown.",
        "the `claude-code-model:` line and `harnessUnknown` only inform.",
    ] {
        assert!(
            doctor.contains(text),
            "The Claude Code adapter section must say {text}"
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
