#[test]
fn readme_documents_verbatim_patch_id_requirement() {
    let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md"))
        .expect("read gate README");
    let text = readme
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(text.contains("git patch-id --verbatim"));
    assert!(text.contains("git patch-id --verbatim` requires git 2.39 or later"));
    assert!(text.contains("upgrade git to 2.39 or later, then retry verify"));
}
