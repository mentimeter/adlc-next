//! Integration tests of the adlc-next binary for the `lifecycle` target.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures and helpers that this target uses.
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
#[path = "../support/review_support.rs"]
mod review_support;
#[path = "../support/run_documents.rs"]
mod run_documents;
#[path = "../support/scenario.rs"]
mod scenario;
#[path = "../support/mod.rs"]
mod support;

// Test modules.
mod adoption_lock;
mod dispatch_fallback;
mod dispatch_in_flight;
mod dispatch_model_base;
mod dispatch_vectors;
mod dispatch_wait;
mod evidence_identity;
mod full_lifecycle;
mod harness_owned_base;
mod javascript_lifecycle;
mod legacy_relation_budget;
mod lifecycle;
mod no_checkout;
mod restart_stopped_run;
mod resume;
mod run_conditions;
mod run_settings;
mod run_writer;
mod serve;
mod serve_native_question;
mod settings_isolation;
mod step_table_upgrade;
mod step_table_vectors;
mod step_walk;
mod stop;
mod team_rules;
mod typescript_lifecycle;
mod worktree;
