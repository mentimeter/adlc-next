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
            &adlc_conformance::target_scratch!("run-tests-vectors"),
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
            &adlc_conformance::target_scratch!("mutate-vectors"),
        );
    }
    eprintln!("mutator vector runtime: {:?}", start.elapsed());
}
