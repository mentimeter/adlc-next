use crate::support;
use adlc_packs::{changes, steps};

const RUN: &str = "T-00000000000000000000000000";

#[test]
fn mutation_may_write_lists_only_the_packs_a_rust_change_uses() {
    let scratch = support::scratch("mutation-may-write");
    let top = scratch.path.clone();
    support::fixture(&top);
    let state = top.join(".git/adlc-next/runs").join(RUN);
    std::fs::create_dir_all(&state).unwrap();
    changes::record_base(&top, &state).unwrap();

    // A change without a pack file keeps every pack's globs.
    std::fs::write(top.join("README.md"), "Synthetic notes\n").unwrap();
    support::commit(&top);
    let all: Vec<String> = steps::may_write_mutation()
        .iter()
        .map(|glob| glob.to_string())
        .collect();
    assert_eq!(steps::may_write_mutation_in_use(&top, &state), all);
    assert!(all.iter().any(|glob| glob.ends_with(".test.ts")), "{all:?}");

    let lib = top.join("src/lib.rs");
    let text = std::fs::read_to_string(&lib).unwrap();
    std::fs::write(&lib, format!("{text}\npub fn synthetic() -> u8 {{ 1 }}\n")).unwrap();
    support::commit(&top);
    let globs = steps::may_write_mutation_in_use(&top, &state);
    assert!(
        globs
            .iter()
            .all(|glob| !glob.ends_with(".ts") && !glob.ends_with(".js")),
        "{globs:?}"
    );
    assert!(globs.iter().any(|glob| glob.ends_with(".rs")), "{globs:?}");
    assert_eq!(
        globs.last().map(String::as_str),
        Some(".adlc/changes/{folder}/mutation.json")
    );
    assert!(globs.len() < all.len(), "{globs:?}");
}
