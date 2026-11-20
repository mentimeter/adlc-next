use super::pack_tools;

#[test]
fn doctor_pack_tools_checks_only_detected_packs_and_never_runs_commands() {
    let top = crate::testutil::temp_dir("doctor-pack-tools");
    let tool = "node_modules/typescript/bin/tsc";
    let has_file = |path: &std::path::Path| path == top.join("package.json");
    assert!(pack_tools(&top, |_| false, |_| false).unwrap().is_empty());
    let lines = pack_tools(&top, has_file, |command| {
        assert!(command.starts_with("node "), "{command}");
        false
    })
    .unwrap();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("pack-tools typescript: missing: "));
    for text in [tool, "node", "on PATH", "Fix:", "npm ci"] {
        assert!(lines[0].contains(text), "{lines:?}");
    }
    assert_eq!(
        pack_tools(
            &top,
            |path| has_file(path) || path == top.join(tool),
            |_| true
        )
        .unwrap(),
        ["pack-tools typescript: ok"]
    );
    let lines = pack_tools(&top, |path| path == top.join("Cargo.toml"), |_| false).unwrap();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("pack-tools rust: missing: cargo on PATH. Fix: "));
}
