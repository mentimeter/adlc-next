use adlc_conformance::vectors;
use serde_json::Value;
use std::fs;

#[test]
fn nested_package_setup_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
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
}
