use std::{collections::BTreeSet, env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=test-repo-packs.txt");
    let source =
        fs::read_to_string("test-repo-packs.txt").expect("Read the test-repo pack registry");
    let packs: Vec<_> = source
        .lines()
        .map(str::trim)
        .filter(|pack| !pack.is_empty())
        .collect();
    assert!(!packs.is_empty(), "List at least one test-repo pack");
    let mut seen = BTreeSet::new();
    for pack in &packs {
        assert!(
            pack.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "Use lowercase pack slugs in test-repo-packs.txt"
        );
        assert!(seen.insert(pack), "Do not repeat a test-repo pack");
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("test_repo_packs.rs");
    fs::write(
        output,
        format!("pub const TEST_REPO_PACKS: &[&str] = &{packs:?};\n"),
    )
    .expect("Write the shared test-repo pack constant");
}
