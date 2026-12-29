//! The integration tests of adlc-gate, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[path = "../support/mod.rs"]
mod support;

mod base_move;
mod bot_accounts;
mod comment;
mod config_only;
mod duplicate_keys;
mod exempt_paths;
mod gate;
mod newer_writer;
mod practices;
mod producer;
mod publication;
mod retroactive;
mod stack;
mod test_first_off;
mod test_first_tests;
