// The contract file uses the shared git fixture as `crate::fixture`, which `main.rs` loads.
#[path = "../../../adlc-conformance/tests/it/affected_tests_contract.rs"]
mod contract;

#[test]
fn affected_tests_contract_runs_against_the_built_core() {
    contract::run_affected_tests_contract(std::path::Path::new(env!("CARGO_BIN_EXE_adlc-next")));
}
