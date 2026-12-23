//! The integration tests of adlc-signals, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
pub use adlc_conformance::repo as fixture;

mod config_only_vectors;
mod git_diff;
mod git_env;
mod no_judge_scope;
mod ownership_contract;
mod phases;
mod practice_reason;
mod remote_signature;
mod retroactive;
mod review;
mod reviewers;
mod safety;
mod scheduling;
mod tail;
mod test_setup_contract;
mod vectors;
