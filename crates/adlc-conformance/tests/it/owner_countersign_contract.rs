//! The contract states the owner countersignature: an opt-in setting of the trusted base,
//! off by default, under which the gate certifies only the exact chain that the owner
//! countersigned. Vectors and named tests pin the behavior.
use adlc_conformance::vectors;
use std::fs;

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn section(contract: &str, start: &str, end: &str) -> String {
    let from = contract
        .find(start)
        .unwrap_or_else(|| panic!("contract has {start}"));
    let to = from
        + contract[from..]
            .find(end)
            .unwrap_or_else(|| panic!("contract has {end} after {start}"));
    flat(&contract[from..to])
}

#[test]
fn contract_states_the_owner_countersignature() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let rule = section(
        &contract,
        "#### Owner countersignature",
        "#### Remote reopens",
    );
    for text in [
        "It is off by default. Without it, the gate does not read a countersignature, and nothing in this section applies.",
        "It never reads the agent's working tree.",
        "`off` in one file does not turn off `required` in the other.",
        "It also requires remote approvals, as `humanGates.remoteApproval: required` does",
        "It fails the gate in `warn` and in `enforce`",
        "Each statement with `Adlc-Actor: person` must be a `plan-approval` or a `feedback-round` with `Adlc-Approval-Source: remote`.",
        "`refs/adlc/countersign/<id>/<commit>`",
        "Its `repository` is the pull request's repository, its `run` is this run, and its `commit` is the closing statement commit.",
        "The gate's own clock is from `issued` until before `expires`.",
        "So each round's certificate needs a new countersignature.",
    ] {
        assert!(rule.contains(text), "§10 must say {text}");
    }
    let settings = flat(&contract);
    for text in [
        "| `ownerCountersign` | `off` or `required`.",
        "| `adlc-next countersign --remote --run ID [--key PATH]` |",
        "| `refs/adlc/countersign/<ticket id>/<commit>` |",
        "A `countersign` refuses `remote-action`: it is for the gate, and the run never acts on it.",
        "The `tool-before.countersign-verb*` vectors pin it.",
    ] {
        assert!(settings.contains(text), "the contract must say {text}");
    }

    let ids = |file: &str| -> Vec<String> {
        vectors::load(file)
            .unwrap()
            .iter()
            .filter_map(|case| case.value["id"].as_str().map(str::to_string))
            .collect()
    };
    let gate = ids("gate/countersign.jsonl");
    for id in [
        "countersign.off-no-countersignature",
        "countersign.off-terminal-approval",
        "countersign.off-ignores-a-forged-countersignature",
        "countersign.required-holds",
        "countersign.policy-requires-it",
        "countersign.required-missing",
        "countersign.required-missing-warn",
        "countersign.policy-required-over-config-off",
        "countersign.other-key",
        "countersign.other-run",
        "countersign.other-repository",
        "countersign.other-commit",
        "countersign.expired",
        "countersign.terminal-approval",
        "countersign.round-terminal",
        "countersign.round-needs-its-own",
    ] {
        assert!(gate.iter().any(|known| known == id), "missing vector {id}");
    }
    let decisions = ids("signing/remote-decision.jsonl");
    for id in [
        "signing.remote-decision.countersign-binds",
        "signing.remote-decision.countersign-other-commit",
        "signing.remote-decision.countersign-unknown-commit",
        "signing.remote-decision.countersign-as-approval",
    ] {
        assert!(
            decisions.iter().any(|known| known == id),
            "missing vector {id}"
        );
    }
    let settings = ids("signals/gates.jsonl");
    for id in [
        "gates.owner-countersign-required",
        "gates.owner-countersign-organisation",
        "gates.owner-countersign-default",
        "gates.owner-countersign-invalid",
    ] {
        assert!(
            settings.iter().any(|known| known == id),
            "missing vector {id}"
        );
    }
    let guard = ids("path-rules/tool-before.jsonl");
    for id in [
        "tool-before.countersign-verb",
        "tool-before.countersign-verb-claude-code",
    ] {
        assert!(guard.iter().any(|known| known == id), "missing vector {id}");
    }

    // The tests that the contract names exist.
    for (file, test) in [
        (
            "crates/adlc-gate/tests/it/gate.rs",
            "fn owner_countersignature_vectors_pass_contract()",
        ),
        (
            "crates/adlc-gate/tests/it/gate.rs",
            "fn a_holding_countersignature_is_named_in_the_status_comment_contract()",
        ),
        (
            "crates/adlc-core/tests/it/remote_decision.rs",
            "fn the_owner_countersigns_the_closing_statement_and_the_run_does_not_act_on_it()",
        ),
    ] {
        let source = fs::read_to_string(root.join(file)).unwrap();
        assert!(source.contains(test), "{file} must hold {test}");
    }
}
