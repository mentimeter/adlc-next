//! Integration tests of the adlc-next binary for the `retroactive` target.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures and helpers that this target uses.
#[path = "../support/existing_steps.rs"]
mod existing_steps;
#[path = "../support/fake_cargo.rs"]
mod fake_cargo;
#[path = "../support/fixture.rs"]
mod fixture;
#[path = "../support/notifier.rs"]
mod notifier;
#[path = "../support/pull_server.rs"]
mod pull_server;
#[path = "../support/review_harness.rs"]
mod review_harness;
#[path = "../support/mod.rs"]
mod support;

// Test modules.
mod retroactive;
mod retroactive_regressions;
mod retroactive_setup;
mod retroactive_steps;
mod retroactive_text;
mod retroactive_vectors;
