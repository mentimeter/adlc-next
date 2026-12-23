use crate::support;
use adlc_packs::steps;
use serde_json::json;

#[test]
fn mixed_rust_and_typescript_changes_run_both_packs_on_their_own_files() {
    if !support::isolate_cargo(
        "mixed_packs::mixed_rust_and_typescript_changes_run_both_packs_on_their_own_files",
    ) {
        return;
    }
    if !support::needs_node(
        "mixed_rust_and_typescript_changes_run_both_packs_on_their_own_files",
        false,
    ) {
        return;
    }
    let s = support::TypeScriptScenario::new(
        "mixed",
        false,
        "node --test test/passing.test.ts",
        json!({
            "rust/check":"node record.mjs rust-check {files}",
            "rust/security-lint":"node record.mjs rust-security {files}",
            "typescript/typecheck":"node record.mjs ts-typecheck {files}",
            "typescript/security-lint":"node record.mjs ts-security {files}"
        }),
    );
    support::fixture(&s.top);
    adlc_packs::changes::record_base(&s.top, &s.state).unwrap();
    std::fs::write(s.top.join("record.mjs"), "import fs from 'node:fs'; fs.writeFileSync('.git/' + process.argv[2] + '.json', JSON.stringify(process.argv.slice(3)));\n").unwrap();
    s.change_source("\n// Changed source.\n");
    let rust_file = s.top.join("src/lib.rs");
    let rust_source = std::fs::read_to_string(&rust_file).unwrap();
    std::fs::write(rust_file, rust_source + "\n// Changed Rust source.\n").unwrap();
    s.built();
    assert_eq!(steps::static_checks(&s.ctx()), steps::Verdict::Pass);
    for (check, expected) in [
        ("rust-check", "src/lib.rs"),
        ("rust-security", "src/lib.rs"),
        ("ts-typecheck", "src/shipping.ts"),
        ("ts-security", "src/shipping.ts"),
    ] {
        let got: serde_json::Value = serde_json::from_slice(
            &std::fs::read(s.top.join(format!(".git/{check}.json"))).unwrap(),
        )
        .unwrap();
        assert_eq!(got, json!([expected]), "{check}");
    }
}
