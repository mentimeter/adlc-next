use adlc_conformance::vectors;
use serde_json::Value;
use std::fs;

#[test]
fn nested_package_setup_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    let schema: Value = serde_json::from_slice(
        &fs::read(root.join("crates/adlc-packs/schema/adlc.pack-1.schema.json")).unwrap(),
    )
    .unwrap();
    let setup = &pack["setup"];
    assert_eq!(setup["packageFile"], "package.json");
    let fix = setup["fix"].as_str().unwrap();
    assert!(
        !fix.contains("repository root"),
        "the fix must not send a nested package to the root: {fix}"
    );
    assert_eq!(
        schema["properties"]["setup"]["properties"]["packageFile"]["type"],
        "string"
    );
    for text in [
        "`setup: {tools, missing, fix, packageFile}`",
        "The nearest package of a file is the nearest folder above it that holds `packageFile`.",
        "the nearest package is the repository root.",
        "It picks the first folder that holds every tool that the command names.",
        "A folder that resolves outside the\n   repository does not count.",
        "`syntaxCheck` runs in that folder, once for all the files that pick it.",
        "The next action names the nearest package as the folder for the install.",
        "Without `packageFile`, mutation `syntaxCheck` also looks under the repository root.",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}
