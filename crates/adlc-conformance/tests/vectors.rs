//! Checks of the vector files themselves. These run on every `cargo test`,
//! with or without the binary.

use adlc_conformance::vectors::{self, Case};
use adlc_conformance::{TEST_REPO_PACKS, core, glob, schema};
use std::collections::BTreeMap;
use std::fs;

fn all_cases() -> Vec<Case> {
    let mut out = Vec::new();
    for file in vectors::list_vector_files() {
        out.extend(vectors::load(&file).unwrap_or_else(|e| panic!("{e}")));
    }
    out
}

fn cases(file: &str) -> Vec<Case> {
    vectors::load(file).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn every_vector_file_has_a_schema() {
    let files = vectors::list_vector_files();
    let unknown: Vec<_> = files
        .iter()
        .filter(|f| schema::spec_for(f).is_none())
        .collect();
    assert!(
        unknown.is_empty(),
        "these vector files have no entry in crates/adlc-conformance/src/schema.rs: {unknown:?}"
    );
    let missing: Vec<_> = schema::SPECS
        .iter()
        .filter(|spec| !files.iter().any(|file| spec.matches_file(file)))
        .map(|spec| spec.file)
        .collect();
    assert!(
        missing.is_empty(),
        "schema.rs names vector files that do not exist: {missing:?}"
    );
    let missing_packs: Vec<_> = TEST_REPO_PACKS
        .iter()
        .map(|pack| format!("mutator/{pack}-test-repo.jsonl"))
        .filter(|file| !files.contains(file))
        .collect();
    assert!(
        missing_packs.is_empty(),
        "listed packs have no test-repo vectors: {missing_packs:?}"
    );
}

#[test]
fn every_vector_matches_its_schema() {
    let mut errors = Vec::new();
    for case in all_cases() {
        if let Err(e) = schema::check_vector(&case.file, &case.value) {
            errors.push(format!("{}: {e}", case.at()));
        }
    }
    assert!(
        errors.is_empty(),
        "vectors that do not match their schema:\n{}",
        errors.join("\n")
    );
}

#[test]
fn ids_are_unique_across_the_suite() {
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    let mut errors = Vec::new();
    for case in all_cases() {
        if let Some(first) = seen.insert(case.id().to_string(), case.at()) {
            errors.push(format!("{} has the same id as {first}", case.at()));
        }
    }
    assert!(errors.is_empty(), "duplicate ids:\n{}", errors.join("\n"));
}

#[test]
fn cited_sections_exist_in_the_contract() {
    let path = vectors::repo_root().join("docs").join("contract.md");
    let Ok(contract) = fs::read_to_string(&path) else {
        core::say(
            "skipped: docs/contract.md is not on this branch, so cited sections were not checked.",
        );
        return;
    };
    let sections = vectors::contract_sections(&contract);
    let mut errors = Vec::new();
    for case in all_cases() {
        let section = case.str("section");
        if !sections.contains(section) {
            errors.push(format!(
                "{}: cites section {section}, which docs/contract.md does not have",
                case.at()
            ));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn glob_vectors_agree_with_the_reference_matcher() {
    let mut errors = Vec::new();
    for case in cases("path-rules/glob.jsonl") {
        let want = case.get("match").as_bool().expect("schema");
        let got = glob::matches(case.str("pattern"), case.str("path"));
        if got != want {
            errors.push(format!(
                "{}: the vector says {want}, the token rules give {got}",
                case.at()
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "glob vectors that contradict the token rules in crates/adlc-conformance/src/glob.rs:\n{}",
        errors.join("\n")
    );
}

#[test]
fn tool_before_vectors_cover_issue_3() {
    // The done-when list of issue #3 names four cases. Keep a vector for each.
    let ids: Vec<String> = cases("path-rules/tool-before.jsonl")
        .iter()
        .map(|c| c.id().to_string())
        .collect();
    for needed in [
        "tool-before.write-content-names-frozen-allowed",
        "tool-before.edit-frozen-denied",
        "tool-before.bash-redirect-into-frozen-denied",
        "tool-before.harness-owned-in-build-allowed",
        "tool-before.harness-owned-in-plan-allowed",
        "tool-before.harness-owned-in-test-first-allowed",
    ] {
        assert!(ids.iter().any(|id| id == needed), "missing vector {needed}");
    }
}

#[test]
fn test_repo_vectors_name_real_files_and_lines() {
    let root = vectors::repo_root();
    let mut errors = Vec::new();
    for case in TEST_REPO_PACKS
        .iter()
        .flat_map(|pack| cases(&format!("mutator/{pack}-test-repo.jsonl")))
    {
        let repo = root.join(case.str("repo"));
        let manifest = if case.id().starts_with("typescript-") {
            "package.json"
        } else {
            "Cargo.toml"
        };
        if !repo.join(manifest).is_file() {
            errors.push(format!(
                "{}: {} has no {manifest}",
                case.at(),
                repo.display()
            ));
            continue;
        }
        let Some(changed) = case.value.get("changed").and_then(|c| c.as_array()) else {
            continue;
        };
        for entry in changed {
            let file = entry["file"].as_str().unwrap_or("");
            let Ok(text) = fs::read_to_string(repo.join(file)) else {
                errors.push(format!(
                    "{}: no file {file} in the test repository",
                    case.at()
                ));
                continue;
            };
            let count = text.lines().count();
            for line in entry["lines"].as_array().into_iter().flatten() {
                let n = line.as_u64().unwrap_or(0) as usize;
                if n == 0 || n > count {
                    errors.push(format!("{}: {file} has {count} lines, not {n}", case.at()));
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn fixture_mutants_apply_cleanly() {
    let repo = vectors::repo_root().join("conformance/packs/rust/test-repo");
    let mut errors = Vec::new();
    for case in cases("mutator/rust-fixture-mutants.jsonl") {
        let text = fs::read_to_string(repo.join(case.str("file"))).unwrap_or_default();
        let line = case.get("line").as_u64().unwrap_or(0) as usize;
        if let Err(e) = adlc_conformance::fixture::replace_on_line(
            &text,
            line,
            case.str("from"),
            case.str("to"),
        ) {
            errors.push(format!("{}: {e}", case.at()));
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn section_map_names_existing_tests() {
    fn table<'a>(text: &'a str, heading: &str) -> BTreeMap<&'a str, &'a str> {
        let section = text
            .split_once(heading)
            .unwrap_or_else(|| panic!("add {heading} and its section map table"))
            .1
            .split("\n## ")
            .next()
            .unwrap();
        let mut rows = BTreeMap::new();
        for line in section.lines().filter(|line| line.starts_with('|')).skip(2) {
            let cells: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
            assert_eq!(cells.len(), 2, "use two columns in {heading}: {line}");
            assert!(
                rows.insert(cells[0], cells[1]).is_none(),
                "remove the duplicate row {} in {heading}",
                cells[0]
            );
        }
        assert!(!rows.is_empty(), "add the section map table in {heading}");
        rows
    }

    let root = vectors::repo_root();
    let contract = fs::read_to_string(root.join("docs/contract.md")).unwrap();
    let readme_dir = root.join("conformance");
    let readme = fs::read_to_string(readme_dir.join("README.md")).unwrap();
    let expected = table(&contract, "## 15. Versions and tests");
    let actual = table(&readme, "## Section map");
    assert_eq!(
        actual.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>(),
        "map each section 15 row exactly once in conformance/README.md"
    );
    for (section, links) in actual {
        let mut found = false;
        let mut checkpoint = false;
        for link in links.split('[').skip(1) {
            let Some((label, target)) = link.split_once("](") else {
                continue;
            };
            let target = target.split(')').next().unwrap().split('#').next().unwrap();
            if section == "The whole run" && target == "../docs/checkpoints/m0.1.md" {
                assert!(readme_dir.join(target).is_file(), "restore {target}");
                checkpoint = true;
                continue;
            }
            let name = label.trim_matches('`');
            let Some((path, function)) = name.rsplit_once("::") else {
                continue;
            };
            let path = [readme_dir.join(path), root.join("crates").join(path)]
                .into_iter()
                .find(|path| path.is_file())
                .unwrap_or_else(|| panic!("{section}: point {name} to an existing test file"));
            assert_eq!(
                path.canonicalize().unwrap(),
                readme_dir.join(target).canonicalize().unwrap(),
                "{section}: link {name} to its test file"
            );
            let source = fs::read_to_string(&path).unwrap();
            let lines: Vec<_> = source.lines().collect();
            let signature = format!("fn {function}(");
            let definition = lines
                .iter()
                .position(|line| line.trim_start().starts_with(&signature))
                .unwrap_or_else(|| panic!("{section}: name an existing test instead of {name}"));
            assert!(
                lines[..definition]
                    .iter()
                    .rev()
                    .take_while(|line| {
                        let line = line.trim();
                        line.starts_with("#[") && line.ends_with(']')
                    })
                    .any(|line| line.contains("test]")),
                "{section}: replace {name} with a function marked #[test]"
            );
            found = true;
        }
        if section == "The whole run" {
            assert!(checkpoint, "{section}: link ../docs/checkpoints/m0.1.md");
        } else {
            assert!(found, "{section}: link a path::fn test");
        }
    }
}
