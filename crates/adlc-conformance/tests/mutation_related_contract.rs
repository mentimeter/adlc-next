use adlc_conformance::vectors;
use serde_json::{Value, json};
use std::fs;

#[test]
fn scoped_related_contract_matches_typescript_pack() {
    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let pack: Value =
        serde_json::from_slice(&fs::read(root.join("packs/typescript/pack.json")).unwrap())
            .unwrap();
    for prefix in [
        json!(["pnpm", "--dir", "{dir}", "exec"]),
        json!(["pnpm", "--dir", "{dir}", "exec", "--"]),
        json!(["pnpm", "-C", "{dir}", "exec"]),
        json!(["pnpm", "-C", "{dir}", "exec", "--"]),
    ] {
        assert!(
            pack["mutation"]["relatedPrefixes"]
                .as_array()
                .unwrap()
                .contains(&prefix),
            "{prefix}"
        );
    }
    for prefix in [
        json!(["yarn", "--cwd", "{dir}", "exec"]),
        json!(["yarn", "--cwd", "{dir}", "exec", "--"]),
    ] {
        assert!(
            !pack["mutation"]["relatedPrefixes"]
                .as_array()
                .unwrap()
                .contains(&prefix),
            "{prefix}"
        );
    }
    for text in [
        "pnpm --dir <dir> exec",
        "pnpm -C <dir> exec",
        "On Windows, the folder check always fails, so scoped forms run the selected command.",
        "file path relative to `<dir>`",
        "symbolic link",
        "mutant runs the selected command",
        "`{dir}` once",
    ] {
        assert!(contract.contains(text), "contract must describe {text}");
    }
}
