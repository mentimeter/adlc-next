//! Contract: a failed test command at build gets at most one rerun of only its failed
//! test files. A pass on that rerun is a recorded flaky pass, never a plain pass.

use adlc_conformance::vectors;
use std::fs;

fn section<'a>(contract: &'a str, heading: &str) -> &'a str {
    let start = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract must have {heading}"));
    let section = &contract[start..];
    &section[..section[4..]
        .find("\n#")
        .map_or(section.len(), |end| end + 4)]
}

fn assert_contains(section: &str, texts: &[&str]) {
    for text in texts {
        assert!(section.contains(text), "section must describe {text}");
    }
}

#[test]
fn contract_states_the_flaky_pass_rule_at_build() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    assert_contains(
        section(&contract, "#### `build`: a failed test command"),
        &[
            "rerun only the failed test\nfiles, once",
            "A pass on that rerun is a **flaky pass**, never a plain pass",
            "A command that the core stopped at its time limit, or that ended by a\n  signal, gets no rerun",
            "No failed test file is a test that `test-first` or `base-proof` froze",
            "A failure of the run's own tests is always a real failure",
            "| Fails, or cannot run | A real failure.",
            "| Passes | A flaky pass. The test command counts as passed, so it spends no try. |",
            "`flaky-test` evidence entry with schema\n  `adlc.flaky-test/1`",
            "the end of both logs",
            "`flakyTests`",
            "The gate status comment names it (§10)",
            "`test-first`, `base-proof`, mutation, the quick test rerun before re-review and the done-when checks never rerun",
        ],
    );
    assert_contains(
        section(&contract, "#### Rerun of failed test files"),
        &[
            "`cargo test` with `--no-fail-fast`",
            "Without `--no-fail-fast`, Cargo stops at the first failed\n  target",
            "`error: <n> targets failed:`",
            "Each entry is `--test <name>`, with an optional `-p <package>` before it",
            "A failed library, binary or doc test target is not a test file",
            "Other packs select no failed test files",
        ],
    );
    assert_contains(
        section(&contract, "#### `tests` reviewer: `flakyTests`"),
        &[
            "`step`, `command`, `failed`, `rerun` and `tail`",
            "last 20 entries",
        ],
    );
    assert_contains(
        section(&contract, "#### Flaky passes"),
        &[
            "does not fail the gate",
            "name the statement's step and tree",
        ],
    );
}

#[test]
fn contract_places_each_flaky_rule_in_its_section() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let position = |text: &str| {
        contract
            .find(text)
            .unwrap_or_else(|| panic!("contract must have {text}"))
    };
    let steps = position("## 6. Steps");
    let interface = position("## 7. The core's interface");
    let gate = position("## 10. The pull request gate");
    let packs = position("## 11. Packs");
    let language = position("### 11.1 Language pack");
    let rule_pack = position("### 11.2 Rule pack");
    let build = position("#### `build`: a failed test command");
    let reviewer = position("#### `tests` reviewer: `flakyTests`");
    let flaky_gate = position("#### Flaky passes");
    let pack = position("#### Rerun of failed test files");
    assert!(
        steps < build && build < interface,
        "§6 states the build rule"
    );
    assert!(
        steps < reviewer && reviewer < interface,
        "§6 states the reviewer field"
    );
    assert!(
        gate < flaky_gate && flaky_gate < packs,
        "§10 states the gate line"
    );
    assert!(
        language < pack && pack < rule_pack,
        "§11.1 states the pack selection"
    );
}
