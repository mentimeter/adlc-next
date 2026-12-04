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
    assert_eq!(globs, ["**/tests.rs", "**/tests/**/*.rs", "tests/**/*.rs"]);
    assert!(steps::formatter_in_use(&scratch.path));
}

#[test]
fn a_repository_without_pack_files_keeps_every_pack() {
    let scratch = support::scratch("test-first-no-pack");
    std::fs::write(scratch.path.join("README.md"), "Synthetic notes\n").unwrap();
    support::commit(&scratch.path);
    let all: Vec<String> = steps::may_write_test_first()
        .iter()
        .map(|glob| glob.to_string())
        .collect();
    assert_eq!(steps::may_write_test_first_in_use(&scratch.path), all);
    assert!(steps::formatter_in_use(&scratch.path));
}

#[test]
fn test_first_may_write_only_rust_files_that_hold_a_test_module() {
    let scratch = support::scratch("test-first-modules");
    support::fixture(&scratch.path);
    assert!(steps::test_module_files(&scratch.path).is_empty());
    let module = "#[cfg(test)]\nmod tests {}\n";
    std::fs::write(
        scratch.path.join("src/with_module.rs"),
        format!("pub fn one() {{}}\n{module}"),
    )
    .unwrap();
    std::fs::write(scratch.path.join("root.rs"), module).unwrap();
    std::fs::write(
        scratch.path.join("src/path_module.rs"),
        "#[cfg(test)]\n#[path = \"other.rs\"]\nmod tests {}\n",
    )
    .unwrap();
    std::fs::write(
        scratch.path.join("src/cfg_only.rs"),
        "// cfg(test) is text here.\n",
    )
    .unwrap();
    std::fs::write(
        scratch.path.join("src/broken.rs"),
        "#[cfg(test)]\nmod tests { fn ( }\n",
    )
    .unwrap();
    let mut files = steps::test_module_files(&scratch.path);
    files.sort();
    assert_eq!(files, ["root.rs", "src/with_module.rs"]);
    // The step's own globs stay the testFiles globs.
    assert!(
        steps::may_write_test_first_in_use(&scratch.path)
            .iter()
            .all(|glob| glob != "**/*.rs")
    );
}

#[test]
fn the_packet_shows_test_module_files_as_folder_globs_where_possible() {
    let scratch = support::scratch("test-first-module-globs");
    support::fixture(&scratch.path);
    let module = "pub fn one() {}\n#[cfg(test)]\nmod tests {}\n";
    // Every Rust file below `crates/one` holds a test module, as does `crates/two/src/a.rs`.
    // `crates/two/src/b.rs` has none, so `crates/two` stays file by file.
    for file in 0..40 {
        let path = scratch.path.join(format!("crates/one/src/m{file:02}.rs"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, module).unwrap();
    }
    std::fs::write(
        scratch.path.join("crates/one/src/tests.rs"),
        "#[test]\nfn t() {}\n",
    )
    .unwrap();
    std::fs::create_dir_all(scratch.path.join("crates/two/src")).unwrap();
    std::fs::write(scratch.path.join("crates/two/src/a.rs"), module).unwrap();
    std::fs::write(
        scratch.path.join("crates/two/src/b.rs"),
        "pub fn two() {}\n",
    )
    .unwrap();
    support::commit(&scratch.path);
    assert_eq!(steps::test_module_files(&scratch.path).len(), 41);
    assert_eq!(
        steps::test_module_globs(&scratch.path),
        ["crates/one/**/*.rs", "crates/two/src/a.rs"]
    );
}

#[test]
fn the_packet_shows_no_test_module_globs_without_test_modules() {
    let scratch = support::scratch("test-first-no-module-globs");
    support::fixture(&scratch.path);
    assert!(steps::test_module_globs(&scratch.path).is_empty());
}
