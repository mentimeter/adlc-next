//! The integration tests of adlc-conformance, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// The shared git fixture, loaded once. A test module uses it as `crate::fixture`.
#[path = "../../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

mod affected_tests_contract;
mod agent_relayed_approval;
mod approval_judge;
mod ci_script;
mod confirmation;
mod core;
mod done_checks_note;
mod first_answer_contract;
mod frozen_test_proof_contract;
mod linked_material_contract;
mod model_fallback;
mod mutation_coverage_contract;
mod mutation_explanations_contract;
mod mutation_parallel_contract;
mod mutation_related_contract;
mod mutation_switched_contract;
mod nested_package_setup_contract;
mod openchamber_approval;
mod pack_check_scope_contract;
mod path_text_contract;
mod planning;
mod retroactive_gh;
mod retroactive_vector_id;
mod review_listed_commands;
mod rust_test_repo;
mod scratch;
mod settings;
mod terminal;
mod test_env_git;
mod test_env_node;
mod test_env_skip;
mod test_first_build_route_contract;
mod test_first_out_of_scope;
mod test_plan_paths_contract;
mod test_plan_paths_in_use_contract;
mod vectors;
