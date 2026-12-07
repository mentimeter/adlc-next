//! The planner retracts only judgment signals, with a reason that plan approval covers (contract 3 and 5).
use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, from: &str, to: &str) -> String {
    let start = contract.find(from).unwrap();
    let end = start + contract[start..].find(to).unwrap();
    contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn signals_contract_states_the_retraction_rules() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let signals = section(&contract, "## 5. Signals", "## 6. Steps");
    for text in [
        "#### Retracting a judgment signal",
        "The one exception is a planner retraction",
        "| `unclear-request` | Yes |",
        "| `outside-dependency` | Yes |",
        "| `behavior-change` | No: it stays the conservative default |",
        "| Every other signal | No |",
        "The reason has 1 to 300 characters.",
        "At `plan`, the core refuses `retraction`, and changes nothing, when an entry breaks one of these rules:",
        "No rule, planner hint or open question raises the signal again at this `done`.",
        "No statement in the checked chain records the signal.",
        "So a rule-raised signal always stays.",
        "The review packet holds the ticket, so each reviewer sees them.",
        "The plan approval covers each retraction:",
        "`Retracted signals`",
        "`conformance/vectors/signals/retract.jsonl` pin these rules.",
        "`signals.json` records `judge: \"unavailable\"`",
        "Only the `plan` step can retract.",
        "A new or changed entry refuses `retraction`.",
        "the approval digest holds them",
    ] {
        assert!(signals.contains(text), "§5 must say {text}");
    }
    let approval = section(
        &contract,
        "#### What the approval covers",
        "#### Tests in the approval",
    );
    for text in [
        "the ticket's `retractions`, each id with its reason",
        "Only a non-empty `retractions` list adds its part to the digest.",
        "A change to a retraction after approval voids the approval.",
    ] {
        assert!(approval.contains(text), "§4 must say {text}");
    }
    let ticket = section(&contract, "## 3. The ticket", "## 4. The spec");
    for text in [
        "`judge` is `unavailable` when `start` needed a judgment and no judge existed (§5). The core writes it once.",
        "`retractions` lists the judgment signals that the planner retracted, each with its reason",
    ] {
        assert!(ticket.contains(text), "§3 must say {text}");
    }
}

#[test]
fn retraction_vectors_cover_each_rule() {
    let text =
        fs::read_to_string(vectors::repo_root().join("conformance/vectors/signals/retract.jsonl"))
            .unwrap();
    let ids: Vec<String> = text
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .map(|v| v["id"].as_str().unwrap().to_string())
        .collect();
    for id in [
        "retract.judge-unavailable-both",
        "retract.judge-verdict-outside",
        "retract.harness-verdict-unclear",
        "retract.harness-gated-unclear",
        "retract.behavior-change-stays",
        "retract.sensitive-code-stays",
        "retract.rule-outside-stays",
        "retract.planner-unclear-stays",
        "retract.planner-hint-stays",
        "retract.diff-judgment-stays",
        "retract.raised-again-stays",
        "retract.chain-stays",
        "retract.absent-signal",
        "retract.empty-reason",
        "retract.duplicate-entry",
        "retract.one-bad-entry-changes-nothing",
        "retract.later-step-refused",
        "retract.later-step-after-approval-refused",
        "retract.later-step-keeps-plan-retraction",
        "retract.later-step-changed-reason-refused",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}
