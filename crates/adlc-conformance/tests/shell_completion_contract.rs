use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract
        .find(start)
        .unwrap_or_else(|| panic!("contract has {start}"));
    let to = contract[from..]
        .find(end)
        .map(|offset| from + offset)
        .unwrap_or_else(|| panic!("contract has {end} after {start}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn contract_states_the_completion_rules() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let completion = section(
        &contract,
        "#### Shell completion",
        "#### Disable, enable or uninstall",
    );
    for text in [
        "`adlc-next completion zsh|bash|fish` prints a completion script",
        "it runs `adlc-next __complete <words…>`",
        "[`verbs.rs`](../crates/adlc-core/src/verbs.rs)",
        "A test fails when the parser and the table disagree.",
        "`__complete` is hidden from `--help`.",
        "It never writes or locks a file and never calls the network or a model.",
        "When its answer is not ready within 50 ms, it prints nothing.",
        "| `answer` | The open question ids of this branch's run, then the options of that question |",
    ] {
        assert!(
            completion.contains(text),
            "Shell completion must say {text}"
        );
    }
    let doctor = section(&contract, "**Shell completion.**", "#### Shell completion");
    for text in [
        "| `completion: ok (<path>)` |",
        "| `completion: installed (<path>)` |",
        "| `completion: missing (<why>). Fix: <fix>` |",
        "It never edits a shell startup file.",
        "| fish | `$XDG_CONFIG_HOME/fish/completions/adlc-next.fish`",
    ] {
        assert!(
            doctor.contains(text),
            "doctor's completion rules must say {text}"
        );
    }
    let agent = section(&contract, "#### Agent verbs", "#### Output on a terminal");
    assert!(
        agent.contains("`__complete` is not an agent verb or a serve op. The shell guard denies an agent command that runs it."),
        "§7.2 must refuse __complete as an agent verb"
    );
}
