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
fn start_says_when_the_judge_is_unavailable() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let signals = section(&contract, "## 5. Signals", "## 6. Steps");
    for text in [
        "#### No judge at `start`",
        "When `signals.json` records `judge: \"unavailable\"`, the `start` reply has a `notice`.",
        "that no signal judge is available: no provider key is set, and the harness runs no judge subagent;",
        "which signals `start` added without a judgment, by the `judge not configured` reasons in the table above",
        "how to make the judge available: set `AI_GATEWAY_API_KEY`, or `ADLC_JUDGE_URL` with `ADLC_JUDGE_API_KEY`",
        "It names `adlc-next doctor`.",
        "The notice does not change the signals or the steps. Without a judge, the lane choice stays conservative.",
    ] {
        assert!(signals.contains(text), "§5 must say {text}");
    }
}

#[test]
fn doctor_names_the_missing_judge_in_a_cloud_session() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let doctor = section(
        &contract,
        "#### Check the setup: `adlc-next doctor`",
        "**Signing problems.**",
    );
    for text in [
        "**Judge in a cloud session.**",
        "doctor prints a `judge: missing:` line after the `gateway` line.",
        "Its fix adds `AI_GATEWAY_API_KEY` to the cloud environment.",
        "Outside a cloud session, doctor prints no `judge` line. The line does not fail doctor.",
    ] {
        assert!(doctor.contains(text), "the doctor section must say {text}");
    }
}
