// The contract file uses the shared git fixture as `crate::fixture`.
#[path = "../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

#[path = "../../adlc-conformance/tests/it/planning.rs"]
mod contract;

#[test]
fn planning_contract_runs_against_the_built_core() {
    contract::recommendation_rule_and_status(std::path::Path::new(env!("CARGO_BIN_EXE_adlc-next")));
}
