//! Integration tests of the adlc-next binary for the `owner` target.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures and helpers that this target uses.
#[path = "../support/fixture.rs"]
mod fixture;
#[path = "../support/planning_hygiene_vectors.rs"]
mod planning_hygiene_vectors;
#[path = "../support/session_discovery.rs"]
mod session_discovery;
#[path = "../support/mod.rs"]
mod support;

// Test modules.
mod approval_signing;
mod human_gates;
mod owner_confirm_guard;
mod owner_confirmation;
mod owner_confirmation_click;
mod relay_approval_log;
mod remote_decision;
mod remote_run;
mod route_pin;
