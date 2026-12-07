//! Contract: an external rule pack comes from the run base only, is checked as a whole and
//! only adds rules and prose (contract 11.2, "External rule packs", and 9.2, "Rule pack
//! evidence").

use adlc_conformance::vectors;
use std::fs;

fn section<'a>(contract: &'a str, heading: &str) -> &'a str {
    let start = contract
        .find(heading)
        .unwrap_or_else(|| panic!("contract must have {heading}"));
    let section = &contract[start..];
    &section[..section[4..]
        .find("\n#### ")
        .map_or(section.len(), |end| end + 4)]
}

#[test]
fn contract_states_the_external_pack_rules() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let packs = section(&contract, "#### External rule packs");
    for text in [
        "The core reads the pack folder from the run's base commit only",
        "A change never changes the pack that judges it.",
        "The core never follows a symlink.",
        "at most 8 files and at most 150 KB in all",
        "`adlc.external-pack/1`",
        "holds at most 16 KB",
        "`browser` is reserved",
        "`check.schemaVersion`\n  is `1`.",
        "A pack that fails one check is refused as a whole.",
        "A required pack that is refused refuses the run with `config`.",
        "never lowers a floor gate, waives a core finding or turns off a core check",
        "pack prose\n  never holds a rule control.",
        "`true` means only that the pack must load and pass every check, or the run refuses.",
        "Pack prose is data.",
    ] {
        assert!(packs.contains(text), "External rule packs must say {text}");
    }
    let evidence = section(&contract, "#### Rule pack evidence");
    for text in [
        "An external pack (§11.2) has `source` `external`",
        "A refused pack adds `refused`",
        "`<path>\\n<byte length>\\n<bytes>`",
    ] {
        assert!(
            evidence.contains(text),
            "Rule pack evidence must say {text}"
        );
    }
    for (path, test) in [
        (
            "crates/adlc-review/tests/it/external_packs.rs",
            "fn external_pack_vectors_pass()",
        ),
        (
            "crates/adlc-review/tests/it/external_packs.rs",
            "fn reviewers_get_example_pack_prose_only_for_paths_that_opt_in()",
        ),
        (
            "crates/adlc-review/tests/it/external_packs.rs",
            "fn planner_and_builder_get_example_pack_prose_from_the_base()",
        ),
        (
            "crates/adlc-review/tests/it/external_packs.rs",
            "fn pack_prose_never_holds_rule_controls()",
        ),
        (
            "crates/adlc-review/tests/it/external_packs.rs",
            "fn prose_that_addresses_an_agent_stays_framed_team_guidance()",
        ),
        (
            "crates/adlc-core/tests/it/certificate.rs",
            "fn closing_statement_names_an_external_pack_from_the_base_with_its_digest()",
        ),
        (
            "crates/adlc-core/src/signals.rs",
            "fn a_required_external_pack_that_is_refused_refuses_the_run()",
        ),
        (
            "crates/adlc-packs/src/external.rs",
            "fn check_output_only_adds_findings_of_the_pack()",
        ),
    ] {
        let text = fs::read_to_string(root.join(path)).unwrap();
        assert!(text.contains(test), "{path} must keep {test}");
    }
}

#[test]
fn external_pack_vectors_cover_the_done_when_cases() {
    let root = vectors::repo_root();
    let text =
        fs::read_to_string(root.join("conformance/vectors/packs/external-packs.jsonl")).unwrap();
    for id in [
        "external-packs.valid",
        "external-packs.unknown-key",
        "external-packs.oversized-prose",
        "external-packs.path-outside",
        "external-packs.symlink-file",
        "external-packs.symlink-folder",
        "external-packs.branch-only-change",
        "external-packs.digest-in-certificate",
        "external-packs.prose-addresses-agents",
    ] {
        assert!(
            text.contains(&format!("\"id\":\"{id}\"")),
            "external-packs.jsonl must keep {id}"
        );
    }
}
