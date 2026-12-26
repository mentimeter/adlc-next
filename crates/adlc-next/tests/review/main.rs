//! Integration tests of the adlc-next binary for the `review` target.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures and helpers that this target uses.
#[path = "../support/fixture.rs"]
mod fixture;
#[path = "../support/review_support.rs"]
mod review_support;
#[path = "../support/mod.rs"]
mod support;

// Test modules.
mod certificate;
mod review;
mod review_listed_commands;
mod review_statements;
mod second_opinion;
mod verify;
