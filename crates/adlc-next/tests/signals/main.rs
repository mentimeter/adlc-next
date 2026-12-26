//! Integration tests of the adlc-next binary for the `signals` target.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures and helpers that this target uses.
#[path = "../support/existing_steps.rs"]
mod existing_steps;
#[path = "../support/fake_cargo.rs"]
mod fake_cargo;
#[path = "../support/fixture.rs"]
mod fixture;
#[path = "../support/gate_server.rs"]
mod gate_server;
#[path = "../support/pull_server.rs"]
mod pull_server;
#[path = "../support/review_harness.rs"]
mod review_harness;
#[path = "../support/mod.rs"]
mod support;
#[path = "../support/template.rs"]
mod template;

// Test modules.
mod signals;
mod signals_adapter;
mod signals_harness_judge;
