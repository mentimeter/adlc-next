use adlc_conformance::vectors;
use std::fs;

fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap()
}

/// The text between two headings, with whitespace collapsed.
fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract
        .find(start)
        .unwrap_or_else(|| panic!("contract has {start}"));
    let to = from
        + contract[from..]
            .find(end)
            .unwrap_or_else(|| panic!("contract has {end}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn signals_contract_states_the_advisory_check() {
    let contract = contract();
    assert!(
        contract.contains(
            "| `dependency-change` | `plan`, `build` and `advisory-check`. No `test-first` |"
        ),
        "§5 must add advisory-check for dependency-change"
    );
    let text = section(&contract, "#### `advisory-check`", "#### `wide-change`");
    for line in [
        "Only the versions at `HEAD` that the same lockfile at the run base did not have.",
        "A version that the base already had is never looked up.",
        "the ecosystem (`crates.io` or `npm`), the package name and the version.",
        "Never file contents, paths, repository names or branch names.",
        "The core uses system curl, so the proxy settings of curl apply.",
        "An advisory with no severity counts as `high`.",
        "`done` asks the owner one question for each advisory: `accept` or `stop`",
        "Its id is `advisory-<advisory id>`.",
        "`accept` needs the owner's reason in `reply`.",
        "Only an owner answer accepts.",
        "`stop` stops the run.",
        "The decision record holds the answer, with the reason in `reply`.",
        "A `not-run` statement with the reason. The step passes and the run goes on",
        "A network problem never stops a run, and the step asks nobody.",
        "A pass writes no statement. The gate does not repeat the check, because the check needs the network.",
        "`done` requires a clean tree before the check, as for a checked step (§9.2).",
    ] {
        assert!(text.contains(line), "§5 `advisory-check` must say {line}");
    }
}

#[test]
fn steps_and_statements_contract_name_the_advisory_check() {
    let contract = contract();
    let steps = section(
        &contract,
        "## 6. Steps",
        "#### The core's checks and the agent's own runs",
    );
    assert!(steps.contains(
        "| `advisory-check` | Nothing | Known advisories of the dependency versions that the change adds (§5); critical and high ones refuse | `dependency-change` |"
    ));
    assert!(
        !steps.contains("`removal-check`, `advisory-check`"),
        "advisory-check is built"
    );
    let kinds = section(&contract, "#### Kinds of statement", "### 9.3 Signing");
    assert!(kinds.contains(
        "The chain can also hold a `not-run` statement of step `advisory-check` (§5). The gate accepts it but never requires it."
    ));
}

#[test]
fn settings_contract_states_the_advisories_config() {
    let contract = contract();
    let text = section(
        &contract,
        "#### Repository `advisories`",
        "#### Reading the config of the run base",
    );
    for line in [
        "`enabled` is `true` by default.",
        "Only the config of the run base can turn the check off.",
        "Each entry holds exactly `id` and `reason`.",
        "An accepted id matches the advisory id or one of its aliases",
        "Unknown keys and invalid entries refuse `config` with the key and its fix.",
        "The core takes the accepted entries of the run base and of the `HEAD` commit.",
        "An uncommitted edit to `.adlc/config.json` does not count.",
    ] {
        assert!(text.contains(line), "§12 `advisories` must say {line}");
    }
    assert!(
        !text.contains("accepted entries of the run base and of the working tree"),
        "§12 `advisories` must not take accepted entries from the working tree"
    );
}

#[test]
fn clean_tree_contract_covers_the_advisory_check() {
    let contract = contract();
    let text = section(
        &contract,
        "#### A clean tree for statements",
        "#### Submodules in the clean check",
    );
    assert!(
        text.contains(
            "Before a checked-step, minimal or `advisory-check` check, the core requires a clean tree and records HEAD."
        ),
        "§9.2 must require a clean tree before advisory-check"
    );
}
