use adlc_conformance::vectors;
use std::fs;

fn section(contract: &str, from: &str, to: &str) -> String {
    let start = contract.find(from).expect("contract has the section");
    let end = start
        + contract[start..]
            .find(to)
            .expect("contract has the next section");
    contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn signals_contract_states_the_harness_judge_route() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let signals = section(&contract, "## 5. Signals", "## 6. Steps");
    for text in [
        "A judgment only decides the signals that rules left undecided. It never removes a signal that a rule added.",
        "#### The judge through the harness",
        "the adapter reports `judgeDispatch` (§8)",
        "A provider route always wins.",
        "The core refuses `judge-dispatch`.",
        "It uses only the reply under that packet's id, and checks the reply itself.",
        "An invalid reply adds every signal of the packet.",
        "Empty text is a missing reply. It adds every signal of the packet.",
        "Only one `none` verdict leaves a signal out.",
        "So its `none` never leaves out a signal that gates an owner or security step.",
        "| `unclear-request` | No: it adds `questions` and `plan-approval` |",
        "`signals.json` records `startJudge`",
        "The tool guard denies every write to `adlc-next/judge/` and to its parent folder, also when no run is open.",
        "| `done` | The diff judgment after `build`, after `minimal` or at the last step | `done` | `<step> · judge` |",
        "Each packet gets one try.",
        "Without a reply, when the packet file exists, the try is spent.",
        "It does not dispatch again.",
        "| It failed or timed out | Empty text, or no reply | `judge reply missing; add conservatively` |",
        "| It refused, or its text breaks the reply check | Its text | `judge reply invalid; add conservatively` |",
        "The harness judge never changes the model fallback of the provider route (§7.4).",
        "`judge not configured (unavailable); add conservatively`",
        "`judge reply invalid; add conservatively`",
        "`judge reply missing; add conservatively`",
        "`judgeRoute: \"harness\"`",
    ] {
        assert!(signals.contains(text), "§5 must say {text}");
    }
    let adapter = section(&contract, "## 8. The adapter", "## 9. Statements");
    assert!(
        adapter.contains("`usage`, `judgeDispatch`."),
        "§8 must list judgeDispatch"
    );
    assert!(
        adapter.contains(
            "The OpenCode adapter reports it unless its plugin option `judgeDispatch` is `false`"
        ),
        "§8 must say that OpenCode reports judgeDispatch by default"
    );
    let eval = section(&contract, "### 7.5 Eval mode", "## 8. The adapter");
    assert!(
        eval.contains("#### Signals without a judge key"),
        "§7.5 must note keyless eval signals"
    );
}

#[test]
fn harness_judge_vectors_cover_missing_invalid_and_uncertain_replies() {
    let text =
        fs::read_to_string(vectors::repo_root().join("conformance/vectors/signals/rules.jsonl"))
            .unwrap();
    let ids: Vec<String> = text
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|v| v["judgeRoute"] == "harness")
        .map(|v| v["id"].as_str().unwrap().to_string())
        .collect();
    for id in [
        "signals.harness.none-leaves-out-only-ungated",
        "signals.harness.outside-dependency-none",
        "signals.harness.no-reply",
        "signals.harness.empty-reply",
        "signals.harness.not-json",
        "signals.harness.signal-outside-packet",
        "signals.harness.unsure-adds",
        "signals.harness.rules-stay",
        "signals.harness.diff-none",
        "signals.harness.diff-no-reply",
        "signals.harness.diff-refused",
        "signals.harness.diff-add",
    ] {
        assert!(ids.iter().any(|known| known == id), "missing vector {id}");
    }
}
