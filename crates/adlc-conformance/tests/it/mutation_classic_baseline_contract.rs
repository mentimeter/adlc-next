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

/// The contract's section on the per-mutant limit and the cache.
fn section(contract: &str) -> &str {
    let start = contract
        .find("#### Mutation: the per-mutant limit and the cache")
        .unwrap();
    let end = contract[start..]
        .find("#### Mutation: saved baselines")
        .unwrap();
    &contract[start..start + end]
}

#[test]
fn classic_baseline_contract_states_each_rule() {
    let contract = contract();
    let section = section(&contract);
    for rule in [
        "The per-mutant limit is `max(60000, 5 * baselineMs)` milliseconds.",
        "`result.json` saves `baselineMs` under the same cache key as the outcomes, before any classic verdict.",
        "**The classic baseline runs only when a classic verdict needs it.**",
        "The switched build never uses the classic baseline.",
        "When no pack of the change has a switch form, the classic baseline runs first",
        "a mutant holds an outcome that the switched build did not decide under this key, such as a carried kill, or an earlier call of the key owed it.",
        "Otherwise it runs in the mutant loop, before the first mutant that the core writes into the source.",
        "A call that has not run it saves `\"baselineMs\": null`.",
        "Only the switched build decides a mutant with the provisional limit.",
        "A classic `killed`, `timeout` or `unviable` outcome follows a passing classic baseline under the same key.",
        "never the provisional limit, and its early stop uses the passed tests of that baseline.",
        "A saved classic outcome of that kind, not carried, is reused only from a result that holds `baselineMs`.",
        "Worker copies run mutants the classic way, so they start only after the classic baseline.",
        "A classic baseline that fails refuses with the cause `baseline-failed`, wherever it runs.",
        "the result saves `\"classicNeeded\": true`, and the next call runs the classic baseline after the stages, before the mutants.",
        "So a call whose switched build decides every mutant runs no classic baseline.",
        "An `invalid` mutant never runs, so it needs no classic baseline.",
    ] {
        assert!(section.contains(rule), "contract must state: {rule}");
    }
    let carry = &contract[contract.find("#### Mutation: carry-over").unwrap()..];
    assert!(
        carry.contains("A new key with a carried mutant always runs the classic baseline again."),
        "contract must state that a carried mutant needs the classic baseline"
    );
    let saved = &contract[contract.find("#### Mutation: saved baselines").unwrap()..];
    assert!(
        saved.contains("`baselineRan` is `true` when the reply ran it."),
        "contract must state the stage of a selected baseline that ran"
    );
}

#[test]
fn classic_baseline_contract_names_its_checks() {
    let root = vectors::repo_root();
    let contract = contract();
    let section = section(&contract);
    for (file, tests) in [
        (
            "crates/adlc-packs/tests/support/mutation_switched_steps.rs",
            &[
                "a_call_whose_switched_build_decides_every_mutant_runs_no_classic_baseline",
                "a_classic_verdict_follows_the_classic_baseline_and_uses_its_limit",
                "a_failing_base_refuses_when_the_classic_baseline_runs",
                "a_cut_classic_baseline_resumes_on_the_next_done_call",
                "a_classic_outcome_without_the_classic_baseline_is_not_reused",
            ][..],
        ),
        (
            "crates/adlc-packs/src/mutation/switched_tests.rs",
            &["the_classic_baseline_is_owed_unless_the_switched_build_decides_every_mutant"][..],
        ),
        (
            "crates/adlc-mutator/tests/it/run_loop.rs",
            &["a_classic_mutant_gets_the_limit_that_before_classic_sets"][..],
        ),
    ] {
        let source = fs::read_to_string(root.join(file)).unwrap();
        for test in tests {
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
}
