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
fn gate_contract_states_when_a_bot_account_passes_without_a_run() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let rule = section(&contract, "#### Bot accounts", "#### Human gate decisions");
    for text in [
        "`gate.botAccounts` is a list of host logins, empty by default.",
        "from the trusted base config or its trusted-base policy.",
        "A pull request's config cannot set it.",
        "The signals that the gate computes from the diff are exactly `dependency-change`.",
        "Any other signal, such as `trust-root-change`, `gate-policy-change` or an uncertain `behavior-change`, keeps the normal rules.",
        "The host API names a listed login as the pull request's author.",
        "The gate never reads the author from commit names or emails.",
        "Its commit list equals the commits of `merge-base(base, head)..head`.",
        "So a commit that a person adds keeps the normal rules.",
        "Dependency update by the bot account `<login>` (gate.botAccounts): the diff raises only `dependency-change`, so the gate required no run.",
        "The bot account rule (gate.botAccounts) did not apply: <reason>. The normal rules apply.",
        "A host that cannot report them keeps the normal rules.",
    ] {
        assert!(rule.contains(text), "§10 must say {text}");
    }
    let tests = fs::read_to_string(root.join("crates/adlc-gate/tests/it/bot_accounts.rs")).unwrap();
    for name in [
        "a_listed_bot_passes_a_dependency_only_pull_request_without_a_run_contract",
        "an_unlisted_author_keeps_the_normal_rules_contract",
        "a_bot_diff_with_another_signal_keeps_the_normal_rules_contract",
        "a_bot_diff_on_a_trust_root_path_keeps_the_normal_rules_contract",
        "a_human_commit_in_a_bot_pull_request_keeps_the_normal_rules_contract",
        "a_list_in_the_pull_request_config_is_not_read_contract",
    ] {
        assert!(
            tests.contains(&format!("fn {name}()")),
            "gate tests pin {name}"
        );
    }
}
