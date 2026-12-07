use adlc_conformance::vectors;
use std::fs;

/// The contract with each run of white space as one space, so a line break in a sentence
/// does not hide it.
fn contract() -> String {
    fs::read_to_string(vectors::repo_root().join("docs/contract.md"))
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The contract's section on the saved baselines of the one-off reply.
fn section(contract: &str) -> &str {
    let start = contract.find("#### Mutation: saved baselines").unwrap();
    let end = contract[start..].find("#### Mutation: outcomes").unwrap();
    &contract[start..start + end]
}

#[test]
fn saved_baselines_contract_states_each_rule() {
    let contract = contract();
    let section = section(&contract);
    for rule in [
        "It does so only when the request holds `\"reuseBaselines\": true`.",
        "The reply saves its baselines in `baselines.json`, in the folder beside the repository that also holds its switched build.",
        "The folder is never in the repository.",
        "The file holds `inputs`: the SHA-256 digest of the core's version, the pack, the selected test command, the changed files and lines of the request, and each Git-visible file of the tree, with its bytes, its link target and its executable bit.",
        "A later reply reuses a saved baseline only when its `inputs` equal the digest of this reply.",
        "A file that cannot be read, a file with another `schema`, a file with other `inputs` and a record that lacks a part are not reused: that baseline runs again.",
        "When a file of the tree cannot be read, there is no digest, and nothing is saved or reused.",
        "Only a passing baseline is saved.",
        "A baseline that changes the tree is not saved.",
        "So the verdicts are the same with and without the saved baselines.",
        "`baselineReused` is `true` when it reused the selected baseline, and `relatedReused` counts the related baselines that it reused.",
    ] {
        assert!(section.contains(rule), "contract must state: {rule}");
    }
    let limits = &contract[contract.find("#### Mutation: known limits").unwrap()..];
    assert!(
        limits.contains("**The environment and saved baselines.**"),
        "contract must state the limit of the saved baselines"
    );
}

#[test]
fn saved_baselines_contract_names_its_checks() {
    let root = vectors::repo_root();
    let contract = contract();
    let section = section(&contract);
    let file = "crates/adlc-packs/tests/it/mutation_saved_baselines.rs";
    let source = fs::read_to_string(root.join(file)).unwrap();
    for test in [
        "a_second_reply_on_an_unchanged_tree_reuses_both_baselines",
        "any_change_to_a_source_a_test_or_the_command_runs_the_baselines_again",
        "a_failing_baseline_is_never_saved_or_reused",
        "a_saved_record_that_cannot_be_read_or_checked_runs_the_baselines_again",
    ] {
        assert!(
            section.contains(&format!("`{test}`")),
            "contract must name {test}"
        );
        assert!(
            source.contains(&format!("fn {test}()")),
            "{file} must hold {test}"
        );
    }
}
