#[test]
fn planning_contract_runs_against_the_built_core() {
    adlc_conformance::planning_contract::recommendation_rule_and_status(std::path::Path::new(
        env!("CARGO_BIN_EXE_adlc-next"),
    ));
}
