//! The integration tests of adlc-signals, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[path = "../../../adlc-evidence/tests/support/repo.rs"]
mod fixture;

mod config_only_vectors;
mod existing_work;
mod git_diff;
mod git_env;
mod no_judge_scope;
mod ownership_contract;
mod phases;
mod remote_signature;
mod review;
mod reviewers;
mod safety;
mod scheduling;
mod sources;
mod tail;
mod test_setup_contract;
mod vectors;
