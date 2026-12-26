//! The integration tests of adlc-conformance, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// The shared git fixture, loaded once. A test module uses it as `crate::fixture`.
pub use adlc_conformance::repo as fixture;

mod affected_tests_contract;
mod agent_relayed_approval;
mod approval_judge;
mod ci_script;
mod confirmation;
mod core;
mod done_checks_note;
mod linked_material_contract;
mod model_fallback;
mod openchamber_approval;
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
