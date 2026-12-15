use crate::{manifest, mutation::related::planned};
use adlc_mutator::Input;
use std::{fs, path::Path};

#[test]
fn scoped_related_falls_back_on_windows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/tmp");
    let scratch = adlc_conformance::fixture::Scratch::new(&root, "related-windows").unwrap();
    fs::create_dir_all(scratch.path.join("packages/web/src")).unwrap();
    let mutants = crate::mutation::builtin("typescript")
        .unwrap()
        .generate(vec![Input {
            file: "packages/web/src/rows.ts".into(),
            bytes: b"export const answer = 42;\n".to_vec(),
            lines: None,
        }])
        .unwrap()
        .mutants;
    assert!(!mutants.is_empty());
    let packs = manifest::builtin().unwrap();
    assert!(
        planned(
            &scratch.path,
            None,
            packs,
            "pnpm --dir packages/web exec vitest run",
            &mutants
        )
        .is_empty()
    );
    assert!(!planned(&scratch.path, None, packs, "vitest run", &mutants).is_empty());
}
