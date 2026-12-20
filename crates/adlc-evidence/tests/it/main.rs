//! The integration tests of adlc-evidence, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[cfg(unix)]
#[path = "../support/groups.rs"]
mod groups;
#[path = "../support/mod.rs"]
mod support;

mod batch_parity;
mod chain;
mod clean_publication;
mod clone;
mod enclosing;
mod eval;
mod evidence;
mod filters;
mod git_program;
mod github;
mod github_live;
mod identity;
mod isolation;
mod patch_id;
mod planted;
mod policy_actor;
mod publication;
mod publication_probe;
mod resolution;
mod sign;
mod trusted_writes;
mod usage_close;
mod usage_snapshot;
mod visual;
mod waiver;
