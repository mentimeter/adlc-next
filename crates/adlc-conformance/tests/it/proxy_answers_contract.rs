//! The contract states when the core takes a proxy answer, what it can never do, and how a
//! run marks one.
use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_states_the_proxy_answer_opt_in_limits_and_marks() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("#### Proxy answers").unwrap();
    let end = start
        + contract[start + 1..]
            .find("\n#### ")
            .expect("a section after Proxy answers");
    let section = &contract[start..end];
    for text in [
        "The run's trusted base sets `humanGates.proxyAnswers` to `allowed`, and no file of the base sets it to `off`.",
        "never from the working tree. Eval runs never take one.",
        "The request is `answer` with `source: proxy` and `proxy`",
        "The question is an open planner question at the `questions` step.",
        "The recorded answer is not `stop`, by its text or by its number.",
        "| The trusted base does not allow proxy answers | `proxy-answer-off` |",
        "`proxy-answer-not-allowed`",
        "So a proxy answer can never approve a plan, reopen a run, stop a run, grant, waive or delegate. It never makes a run\ncertify",
        "Run state and the ticket record it `by: proxy`.",
        "`status` lists it in `proxyAnswers`",
        "The `gate-record` of the closing statement counts it in `proxy`, apart from `person`",
        "The gate fails a run with a proxy answer when the trusted base does not allow proxy answers",
        "The shell `answer` verb takes no `source` and no `proxy`, so only the tool can send a proxy answer.",
        "The questions packet tells the agent how to send one.",
        "the step is `questions`, an open planner question remains, and the run's\ntrusted base allows proxy answers.",
        "the note names the tool action and its fields: `adlc_next` with action `answer`, `question`,\n  `text` and `proxy`.",
        "only the Claude Code tool can send one, and asks the agent\n  to relay each question to the owner.",
        "The note changes no rule.",
        "- The request has no `reply`. `reply` holds only the owner's own words, and a proxy is not the owner.",
        "- The request may have `proxyNote`: the proxy's own note on its answer",
        "| A proxy answer with `reply`, an invalid `proxyNote`, or `proxyNote` without `source: proxy` | `bad-request` |",
        "| Any other op with `proxyNote` | `proxy-answer-not-allowed` |",
        "Run state keeps the proxy's note in `proxyNotes`, by question id, apart from the answer's `reply`.",
        "The note is the proxy's words, never the owner's, and it approves nothing.",
        "- The decision record entry has `proxyNote` when the proxy gave a note.",
        "the note also says to put the proxy's own words in `proxyNote`, never in `reply`.",
        "- Under Claude Code, the note leads the `instruction`, before any text that relays questions to the owner.",
        "the agent never answers for the owner, and relays each question that no proxy\n  answers to the owner.",
    ] {
        assert!(
            section.contains(text),
            "The Proxy answers section must say {text}"
        );
    }
    // The setting is in the humanGates table, off by default, and a vector pins it.
    assert!(contract.contains("| `proxyAnswers` | `off` or `allowed`."));
    assert!(contract.contains("The `gates.proxy-answers-*` vectors pin `proxyAnswers`."));
    let vectors =
        fs::read_to_string(vectors::repo_root().join("conformance/vectors/signals/gates.jsonl"))
            .unwrap();
    for id in ["gates.proxy-answers-allowed", "gates.proxy-answers-invalid"] {
        assert!(vectors.contains(&format!("\"id\":\"{id}\"")), "{id}");
    }
    // Doctor says that only the tool sends a proxy answer.
    assert!(contract.contains(
        "Where `proxyAnswers` is `allowed`, a `human-gates proxyAnswers: note:` line follows."
    ));
    assert!(contract.contains(
        "only the Claude Code\n  `adlc_next` tool can send a proxy answer, and that the shell `answer` verb and the OpenCode tool cannot"
    ));
    // Doctor reads the setting from the base and says allowed, off or a config error.
    for text in [
        "doctor prints one `proxy-answers:` line after the human gate lines. It reads\n`humanGates.proxyAnswers` from the local default branch ref, as a run reads its trusted base, and never from the working\ntree",
        "| `proxy-answers: allowed on <ref>; a proxy answer never approves, stops, grants, waives or delegates` |",
        "| `proxy-answers: off on <ref>` | The base sets `off`, or does not set the key. |",
        "| `proxy-answers: cannot read the base (no default branch ref), so it counts as off` | No single default branch ref is found, or the refs cannot be read. |",
        "| `proxy-answers: cannot read <ref>, so it counts as off` | The default branch ref is found, but it cannot be read. |",
        "| `proxy-answers: config error on <ref>: <what> Fix: <fix>` | The base config is invalid. |",
        "An off line suggests nothing.",
        "When this line and the working-tree `human-gates proxyAnswers` line disagree, this line decides",
    ] {
        assert!(
            contract.contains(text),
            "The doctor section must say {text}"
        );
    }
    // A base that cannot be read is never shown as allowed.
    for row in contract
        .lines()
        .filter(|line| line.starts_with("| `proxy-answers: cannot read"))
    {
        assert!(row.contains("so it counts as off"), "{row}");
        assert!(!row.contains("allowed"), "{row}");
    }
    // A proxy answer never counts as a person's at the gate.
    assert!(contract.contains("`proxy` counts proxy answers (§12, \"Proxy answers\")."));
    assert!(contract.contains("answered by a proxy, not a person"));
}
