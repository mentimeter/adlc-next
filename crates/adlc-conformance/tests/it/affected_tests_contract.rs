//! Contract 4, changed tests, against the binary.
use adlc_conformance::affected_tests_contract::run_affected_tests_contract;

#[test]
fn affected_tests_contract() {
    let Some(bin) = adlc_conformance::core::bin_or_skip("affected_tests_contract") else {
        return;
    };
    run_affected_tests_contract(&bin);
}
