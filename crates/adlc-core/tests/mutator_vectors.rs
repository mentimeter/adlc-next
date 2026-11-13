use std::path::Path;
#[test]
fn substitute_vectors() {
    adlc_conformance::mutator::run_substitute_vectors(Path::new(env!("CARGO_BIN_EXE_adlc-next")));
}
#[test]
fn run_tests_vectors() {
    adlc_conformance::mutator::run_test_repo_vectors(
        Path::new(env!("CARGO_BIN_EXE_adlc-next")),
        "run-tests",
        Path::new(env!("CARGO_TARGET_TMPDIR")),
    );
}
#[test]
fn mutate_vectors() {
    let start = std::time::Instant::now();
    adlc_conformance::mutator::run_test_repo_vectors(
        Path::new(env!("CARGO_BIN_EXE_adlc-next")),
        "mutate",
        Path::new(env!("CARGO_TARGET_TMPDIR")),
    );
    eprintln!("mutator vector runtime: {:?}", start.elapsed());
}
