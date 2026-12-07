//! The integration tests of adlc-models, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[path = "../support/mod.rs"]
mod support;

mod approval_route;
mod config;
mod curl_check;
mod dispatch;
mod family;
mod gateway;
mod judge;
mod key;
mod model_base_parse;
mod model_base_serves;
mod parallel;
mod role;
mod route;
mod second_opinion;
mod spend;
mod timeout;
mod usage;
