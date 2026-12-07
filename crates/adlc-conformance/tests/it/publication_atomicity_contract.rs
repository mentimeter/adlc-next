use adlc_conformance::vectors;
use std::fs;

#[test]
fn publication_contract_states_per_destination_atomicity_limits() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("### 9.3 Signing").expect("contract has §9.3");
    let end = contract
        .find("### 9.4 Raw evidence")
        .expect("contract has §9.4");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(!section.contains("in one atomic push. "), "{section}");
    for text in [
        "in one atomic push per destination.",
        "A push is atomic per destination only.",
        "`receive.hideRefs` or `transfer.hideRefs` rejects a hidden ref outside git's ref transaction",
        "A remote with several push URLs gets one push per URL, one after another.",
    ] {
        assert!(section.contains(text), "§9.3 must say {text}");
    }
    let limits = contract[end..]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        limits.contains("A committed blob that already has a CR gets no such exception"),
        "§9.4 limits must keep CR blobs out of the autocrlf exception"
    );
}
