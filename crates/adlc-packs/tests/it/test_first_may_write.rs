use crate::support;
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
fn a_typescript_only_repository_uses_only_typescript_globs_and_its_format_check() {
    // A root file committed beside the TypeScript code, and whether a formatter is in use.
    let rows: [(Option<(&str, &str)>, bool); 4] = [
        (None, false),
        (Some((".prettierrc.json", "{}\n")), false),
        (
            Some((
                ".adlc/config.json",
                "{\"repositoryChecks\":[{\"name\":\"format\",\"kind\":\"format\",\"command\":\"node fmt.mjs {files}\"}]}\n",
            )),
            true,
        ),
        (
            Some((
                ".adlc/config.json",
                "{\"repositoryChecks\":[{\"name\":\"format\",\"command\":\"node fmt.mjs {files}\"}]}\n",
            )),
            false,
        ),
    ];
    for (file, formatter) in rows {
        let scratch = support::scratch("test-first-typescript");
        if let Some((name, text)) = file {
            std::fs::create_dir_all(scratch.path.join(name).parent().unwrap()).unwrap();
            std::fs::write(scratch.path.join(name), text).unwrap();
        }
        typescript_only(&scratch.path);
        let ids: Vec<_> = steps::packs_in_use(&scratch.path)
            .iter()
            .map(|pack| pack.id.as_str())
            .collect();
        assert_eq!(ids, ["typescript"], "{file:?}");
        let globs = steps::may_write_test_first_in_use(&scratch.path);
        assert!(globs.iter().all(|glob| !glob.ends_with(".rs")), "{globs:?}");
        assert!(globs.contains(&"**/*.test.ts".to_string()), "{globs:?}");
        assert_eq!(
            steps::formatter_in_use(&scratch.path),
            formatter,
            "{file:?}"
        );
    }
}

#[test]
fn a_rust_only_repository_uses_only_rust_globs_and_its_repository_formatter() {
    for (config, formatter) in [
        (None, false),
        (
            Some(
                "{\"repositoryChecks\":[{\"name\":\"format\",\"kind\":\"format\",\"command\":\"node fmt.mjs {files}\"}]}\n",
            ),
            true,
        ),
    ] {
        let scratch = support::scratch("test-first-rust");
        support::fixture(&scratch.path);
        if let Some(text) = config {
            std::fs::create_dir_all(scratch.path.join(".adlc")).unwrap();
            std::fs::write(scratch.path.join(".adlc/config.json"), text).unwrap();
            support::commit_config(&scratch.path);
        }
        let globs = steps::may_write_test_first_in_use(&scratch.path);
        assert_eq!(globs, ["**/tests.rs", "**/tests/**/*.rs", "tests/**/*.rs"]);
        assert_eq!(
            steps::formatter_in_use(&scratch.path),
            formatter,
            "{config:?}"
        );
    }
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
    // Every pack stays, so the format check of the Go pack stays too: `gofmt` needs no config.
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
