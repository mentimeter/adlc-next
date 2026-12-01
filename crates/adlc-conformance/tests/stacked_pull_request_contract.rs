use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract
        .find(start)
        .unwrap_or_else(|| panic!("contract has {start}"));
    let to = from
        + contract[from..]
            .find(end)
            .unwrap_or_else(|| panic!("contract has {end} after {start}"));
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn gate_contract_states_which_run_and_diff_a_stacked_pull_request_gets() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let gate = section(&contract, "#### Stacked pull requests", "## 11. Packs");
    for text in [
        "A changed ticket is merged when the same ticket path exists on the base commit.",
        "Exactly one changed ticket must not be merged. That ticket is the child.",
        "The chain must reach every merged ticket on the branch, with no loop.",
        "The gate then judges the child run only.",
        "The gate judges the same diff as for any pull request: `merge-base(base, head)..head`.",
        "Stacked pull request: judged run `<child>` only. Its merged parent runs: `<parent>`.",
        "The gate fails closed.",
        "| The child has no `links.stack.parent` | Rebase without the parent's commits |",
        "`git rebase --onto main <parent branch>`",
        "With one changed ticket, the gate judges that run as before and adds no line.",
    ] {
        assert!(gate.contains(text), "§10 must say {text}");
    }
    let ticket = section(
        &contract,
        "#### The stack parent",
        "#### Existing work in the ticket",
    );
    for text in [
        "With one such ticket, the core records its run id as the stack parent.",
        "the parent is the one ticket that no other carried ticket names in `links.stack.parent`.",
        "A planner's value is replaced.",
        "A run for existing work keeps `links.stack.parent: null`.",
    ] {
        assert!(ticket.contains(text), "§3 must say {text}");
    }
}
