//! Integration tests of the adlc-next binary for the `dashboard` target.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures and helpers that this target uses.
#[path = "../support/fixture.rs"]
mod fixture;
#[path = "../support/mod.rs"]
mod support;

// Test modules.
mod dashboard;
mod dashboard_live;
mod dashboard_render;
mod dashboard_web;
mod learn;
mod learn_ci;
mod learn_export;
mod learn_propose;
mod learn_retire;
mod measure_verb;
mod record_stats;
mod report;
mod run_record_vectors;
mod run_stats_vectors;
mod run_usage;
mod run_usage_extra;
mod runs;
mod session_learnings;
