//! The contract states how enable, disable and uninstall change the Claude Code settings.
use adlc_conformance::vectors;
use std::fs;

#[test]
fn contract_states_the_claude_code_lifecycle_rules() {
    let contract = &fs::read_to_string(vectors::repo_root().join("docs/contract.md")).unwrap();
    let start = contract.find("#### Disable, enable or uninstall").unwrap();
    let end = contract.find("#### Update the core").unwrap();
    let section = &contract[start..end];
    for text in [
        "except `enable --project`",
        "`adlc-next/hook.mjs` and\n`commands/adlc-next.md`",
        "A hook entry is the adapter's when its command is exactly a command of",
        "Every other key, hook group and hook entry stays.",
        "A second\n  enable changes nothing.",
        "is refused and stays as it is.",
        "the old text goes to `<file>.adlc-next.bak` next to the file, with the same permissions.",
        "Restart Claude Code after a change to its hooks.",
    ] {
        assert!(
            section.contains(text),
            "The lifecycle section must say {text}"
        );
    }
}
