//! The integration tests of adlc-models, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[path = "../support/mod.rs"]
mod support;

mod config;
mod dispatch;
mod family;
mod model_base_parse;
mod parallel;
mod role;
mod second_opinion;
mod spend;
mod usage;
