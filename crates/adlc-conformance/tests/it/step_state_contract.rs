use adlc_conformance::vectors;
use std::fs;

/// The text between two headings, with whitespace collapsed.
fn section(start: &str, end: &str) -> String {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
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
fn contract_keeps_the_wait_count_until_a_pass_or_an_owner_answer() {
    let child = section(
        "#### Rules for `done`: a running planner or builder",
        "#### Rules for `done`: a dispatched subagent of any role",
    );
    assert!(
        child.contains("adds no try for the first 10 at a step"),
        "the child wait rule must count per step"
    );
    assert!(
        child.contains("the same limit and the same wait count as for verifier waits below"),
        "child waits and verifier waits must share one count"
    );
    let verifier = section(
        "#### Rules for `done`: waiting for the verifier",
        "#### Rules for `done`: planning steps",
    );
    for line in [
        "The first 10 waits at a step (`WAIT_LIMIT`) add no tries.",
        "A pass of the step, an owner's answer or a reopen of the step resets the wait count.",
        "A `done` that the core refuses before the step check, such as for a dirty tree, keeps the wait count.",
        "`an_early_refused_done_keeps_the_wait_count`",
    ] {
        assert!(
            verifier.contains(line),
            "the verifier wait rule must say {line}"
        );
    }
    for stale in [
        "A non-waiting `done`",
        "first 10 consecutive waits",
        "first 10 in a row",
    ] {
        assert!(
            !verifier.contains(stale) && !child.contains(stale),
            "the wait rules must not say {stale}"
        );
    }
}

#[test]
fn contract_ends_the_previous_signals_digest_after_the_rename() {
    let digests = section("#### Signal digests", "Pack checks derive `tests_required`");
    for line in [
        "During recovery, the core accepts either digest.",
        "The first save of `state.json` after `signals.json` holds the new digest clears `previous_signals_sha256`.",
        "From then on, the core refuses the previous file.",
    ] {
        assert!(digests.contains(line), "§ Signal digests must say {line}");
    }
}
