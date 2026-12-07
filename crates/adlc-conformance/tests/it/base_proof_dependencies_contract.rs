use adlc_conformance::vectors;
use std::fs;

fn contract_between(start: &str, end: &str) -> String {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let from = contract
        .find(start)
        .expect("contract has the start heading");
    let to = from
        + contract[from..]
            .find(end)
            .expect("contract has the end heading");
    contract[from..to]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn base_proof_contract_states_where_dependencies_come_from() {
    let section = contract_between("#### `base-proof`\n", "#### `base-proof`: Run C");
    for text in [
        "Dependencies in each export come from the checkout.",
        "A pack names its dependency folder in `setup.dependencies`",
        "Next to each `setup.packageFile` of the base, the core copies the checkout's installed dependency folder into the export, unless the base tracks that folder.",
        "In the TypeScript pack, this is `node_modules` next to each `package.json`.",
        "A write by the test command into the export's dependency folder never reaches the checkout.",
        "Each export gets a fresh copy. The copy from Run A does not carry over to Run B.",
        "The dependencies are the ones installed in the checkout, not the ones that the base would install.",
        "a dependency link is absolute, or it or a chain of links leads out of the export,",
        "The next action is the pack's `setup.fix`, done in that package folder.",
        "When Run A fails without a recognized test report and a base package has no dependency folder in the checkout, the refusal names that package folder.",
    ] {
        assert!(section.contains(text), "§6 base-proof must say {text}");
    }
}

#[test]
fn tool_setup_contract_lists_the_dependency_folder() {
    let section = contract_between("#### Tool setup", "**Nested packages.**");
    for text in [
        "`setup: {tools, missing, fix, packageFile}`, and also `setup.dependencies`:",
        "| `dependencies` | Optional; needs `packageFile`. The folder name next to `packageFile` that holds the installed dependencies, such as `node_modules`.",
    ] {
        assert!(section.contains(text), "§11.1 Tool setup must say {text}");
    }
}
