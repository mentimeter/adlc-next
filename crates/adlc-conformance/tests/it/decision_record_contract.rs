//! The contract text for how the core commits the decision record.
use adlc_conformance::vectors;
use std::fs;

#[test]
fn the_record_commit_reads_no_replace_ref_and_checks_its_own_change() {
    let contract = fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract
        .find("#### The decision record")
        .expect("contract has the decision record subsection");
    let end = start
        + contract[start + 1..]
            .find("\n#### ")
            .expect("the subsection ends at the next heading");
    let section = contract[start..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for text in [
        "Every read and write for the record turns off replace refs, grafts, fsmonitor and clone filter programs.",
        "A finish refuses `replace-ref` while the clone has any ref under `refs/replace/`.",
        "the core checks that the new commit has the old tip as its only parent and changes only the record.",
        "Clone or worktree config that names a signing program path or `gpg.ssh.defaultKeyCommand` refuses the signed write",
    ] {
        assert!(section.contains(text), "§7.2 must say {text}");
    }
}
