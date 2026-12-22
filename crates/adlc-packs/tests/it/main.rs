//! The integration tests of adlc-packs, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[path = "../../../adlc-evidence/tests/support/repo.rs"]
mod evidence_repo;
#[path = "../support/mod.rs"]
mod support;
#[path = "../../../adlc-evidence/tests/support/template.rs"]
mod template;

mod autocrlf_config;
mod base_proof;
mod changed_lines;
mod changes;
mod command;
mod config;
mod config_commands;
mod config_hooks;
mod filter_regressions;
mod filters;
mod forged_state;
mod lint_core_vectors;
mod manifest;
mod measure_check_vectors;
mod measure_findings;
mod measure_judgment_vectors;
mod measure_run;
mod measure_verdict_vectors;
mod mixed_packs;
mod mutation_command;
mod mutation_coverage;
mod mutation_may_write;
mod mutation_optional;
mod mutation_pack;
mod mutation_related;
mod mutation_saved_baselines;
mod mutation_switched;
mod mutation_switched_typescript;
mod planning_paths;
mod portable;
mod process_groups;
mod python_pack;
mod reconcile_vectors;
mod ruby_pack;
mod rule_pack_vectors;
mod rust_pack;
mod snapshot_diff;
mod static_overlap;
mod steps;
mod storybook_practice;
mod test_data;
mod test_first_may_write;
mod test_modules;
mod test_record;
mod test_results;
mod ticket_seal;
mod typescript_mutation;
mod typescript_pack;
mod typescript_test_repo;
mod visual_check_vectors;
