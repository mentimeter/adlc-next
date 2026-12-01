mod support;
use adlc_packs::steps;
use std::path::Path;

fn typescript_only(top: &Path) {
    std::fs::create_dir_all(top.join("src")).unwrap();
    std::fs::write(top.join("package.json"), "{\"name\":\"synthetic\"}\n").unwrap();
    std::fs::write(
        top.join("src/sum.ts"),
        "export const sum = (a: number, b: number) => a + b;\n",
    )
    .unwrap();
    support::commit(top);
}

#[test]
fn a_typescript_only_repository_uses_only_typescript_globs_and_no_formatter() {
    let scratch = support::scratch("test-first-typescript");
    typescript_only(&scratch.path);
    let ids: Vec<_> = steps::packs_in_use(&scratch.path)
        .iter()
        .map(|pack| pack.id.as_str())
        .collect();
    assert_eq!(ids, ["typescript"]);
    let globs = steps::may_write_test_first_in_use(&scratch.path);
    assert!(globs.iter().all(|glob| !glob.ends_with(".rs")), "{globs:?}");
    assert!(globs.contains(&"**/*.test.ts".to_string()), "{globs:?}");
    assert!(!steps::formatter_in_use(&scratch.path));
}

#[test]
fn a_rust_only_repository_uses_only_rust_globs_and_its_formatter() {
    let scratch = support::scratch("test-first-rust");
    support::fixture(&scratch.path);
    let globs = steps::may_write_test_first_in_use(&scratch.path);
    assert_eq!(
        globs,
        [
            "**/*.rs",
            "**/tests.rs",
            "**/tests/**/*.rs",
            "tests/**/*.rs"
        ]
    );
    assert!(steps::formatter_in_use(&scratch.path));
}

#[test]
fn a_repository_without_pack_files_keeps_every_pack() {
    let scratch = support::scratch("test-first-no-pack");
    std::fs::write(scratch.path.join("README.md"), "Synthetic notes\n").unwrap();
    support::commit(&scratch.path);
    let all: Vec<String> = steps::may_write_test_first_step()
        .iter()
        .map(|glob| glob.to_string())
        .collect();
    assert_eq!(steps::may_write_test_first_in_use(&scratch.path), all);
    assert!(steps::formatter_in_use(&scratch.path));
}
