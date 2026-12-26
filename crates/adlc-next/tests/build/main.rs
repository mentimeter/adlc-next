//! Integration tests of the adlc-next binary for the `build` target.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures and helpers that this target uses.
#[path = "../support/fixture.rs"]
mod fixture;
#[path = "../support/scenario.rs"]
mod scenario;
#[path = "../support/mod.rs"]
mod support;

#[path = "../support/pull_request_checks.rs"]
mod pull_request_checks;

// Test modules.
mod build_steps;
mod commit_subjects;
mod kept_build_vectors;
mod merged_branch;
mod mutation_step;
mod publication;
mod pull_request_step;
mod rebase;
mod run_branch_push;
mod test_command;
mod test_first_out_of_scope;
mod test_first_packs;
mod tool_before;
