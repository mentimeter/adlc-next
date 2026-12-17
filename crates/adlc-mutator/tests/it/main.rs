//! The integration tests of adlc-mutator, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[path = "../support/mod.rs"]
mod support;

mod determinism;
mod language_free;
mod rules;
mod run_loop;
mod sandbox;
mod select;
mod statements;
mod substitute;
mod switched;
