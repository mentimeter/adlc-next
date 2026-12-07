use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_describes_the_syntax_check_record() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    for text in [
        "Each mutant that ran records `syntaxCheck`",
        "| `not-run` |",
        "| `pass` |",
        "| `fail` |",
        "`syntaxCheck.reason`",
        "cut to\n200 characters",
        "`timed out`",
    ] {
        assert!(contract.contains(text), "contract must say {text}");
    }
    let vectors =
        fs::read_to_string(root.join("conformance/vectors/mutator/rust-test-repo.jsonl")).unwrap();
    assert!(vectors.contains("\"syntaxCheckRecorded\":true"));
}
