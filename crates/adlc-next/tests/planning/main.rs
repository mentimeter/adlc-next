//! Integration tests of the adlc-next binary for the `planning` target.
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
#[path = "../support/planning_hygiene_vectors.rs"]
mod planning_hygiene_vectors;
#[path = "../support/pull_server.rs"]
mod pull_server;
#[path = "../support/review_harness.rs"]
mod review_harness;
#[path = "../support/run_documents.rs"]
mod run_documents;
#[path = "../support/scenario.rs"]
mod scenario;
#[path = "../support/session_discovery.rs"]
mod session_discovery;
#[path = "../support/mod.rs"]
mod support;

// Test modules.
mod commit_plan_files;
mod eval;
mod eval_handover_stop_vectors;
mod eval_stop_reply_vectors;
mod manual_checks;
mod owner_wait_vectors;
mod plan_hygiene;
mod plan_hygiene_locked;
mod plan_hygiene_stages;
mod plan_invalid_config;
mod plan_review;
mod planning;
mod premortem;
mod related_handoff;
mod request_concerns_fixture;
mod run_hygiene_vectors;
mod settings_isolation;
mod settle_question_vectors;
mod start_cleanup;
mod start_context;
mod start_request_relation;
