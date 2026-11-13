use std::path::Path;
#[test]
fn substitute_vectors() {
    adlc_conformance::mutator::run_substitute_vectors(Path::new(env!("CARGO_BIN_EXE_adlc-next")));
}
#[test]
fn run_tests_vectors() {
    for pack in adlc_conformance::TEST_REPO_PACKS {
        adlc_conformance::mutator::run_test_repo_vectors(
            Path::new(env!("CARGO_BIN_EXE_adlc-next")),
            pack,
            "run-tests",
            Path::new(env!("CARGO_TARGET_TMPDIR")),
        );
    }
}
#[test]
fn mutate_vectors() {
    let start = std::time::Instant::now();
    for pack in adlc_conformance::TEST_REPO_PACKS {
        adlc_conformance::mutator::run_test_repo_vectors(
            Path::new(env!("CARGO_BIN_EXE_adlc-next")),
            pack,
            "mutate",
            Path::new(env!("CARGO_TARGET_TMPDIR")),
        );
    }
    eprintln!("mutator vector runtime: {:?}", start.elapsed());
}
