use adlc_conformance::vectors;
use std::fs;

#[test]
fn base_proof_contract_states_where_dependencies_come_from() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("#### `base-proof`\n")
        .expect("contract has the base-proof section");
    let end = contract
        .find("#### `base-proof`: Run C")
        .expect("contract has the base-proof Run C section");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "Dependencies in each export come from the checkout.",
        "Next to each `package.json` of the base, the core copies the checkout's installed `node_modules` folder into the export, unless the base tracks that folder.",
        "A write by the test command into the export's `node_modules` never reaches the checkout.",
        "Each export gets a fresh copy. The copy from Run A does not carry over to Run B.",
        "The dependencies are the ones installed in the checkout, not the ones that the base would install.",
        "a dependency link is absolute, or it or a chain of links leads out of the export,",
        "The next action is to reinstall the dependencies in that package folder, for example with `npm ci`.",
        "When Run A fails without a recognized test report and a base package has no `node_modules` in the checkout, the refusal names that package folder.",
    ] {
        assert!(section.contains(text), "§6 base-proof must say {text}");
    }
}
