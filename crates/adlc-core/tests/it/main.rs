//! The integration tests of adlc-core, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[path = "../support/existing_steps.rs"]
mod existing_steps;
#[path = "../../../adlc-evidence/tests/support/repo.rs"]
mod fixture;
#[path = "../support/gate_server.rs"]
mod gate_server;
#[path = "../support/planning_hygiene_vectors.rs"]
mod planning_hygiene_vectors;
#[path = "../support/pull_server.rs"]
mod pull_server;
#[path = "../../../adlc-review/tests/support/mod.rs"]
mod review_support;
#[path = "../support/run_documents.rs"]
mod run_documents;
#[path = "../support/mod.rs"]
mod support;
#[path = "../../../adlc-evidence/tests/support/template.rs"]
mod template;

mod adapter_ops;
mod adoption_lock;
mod affected_tests;
mod approval_signing;
mod artifacts_command;
mod build_steps;
mod certificate;
mod claude_chat_approval;
mod claude_code_hook;
mod claude_code_lifecycle;
mod claude_code_mcp_protocol;
mod claude_code_setup;
mod cli;
mod commit_plan_files;
mod commit_subjects;
mod completion;
mod dashboard;
mod dashboard_live;
mod dashboard_render;
mod dispatch_fallback;
mod dispatch_in_flight;
mod dispatch_model_base;
mod dispatch_vectors;
mod dispatch_wait;
mod doctor;
mod doctor_checks;
mod doctor_runs;
mod eval;
mod eval_handover_stop_vectors;
mod eval_stop_reply_vectors;
mod evidence_identity;
mod feedback;
mod full_lifecycle;
mod gate_cli;
mod harness_owned_base;
mod human_gates;
mod init;
mod javascript_lifecycle;
mod learn;
mod learn_ci;
mod learn_export;
mod learn_propose;
mod learn_retire;
mod legacy_relation_budget;
mod lifecycle;
mod manual_checks;
mod measure_verb;
mod merged_branch;
mod mutation_step;
mod no_checkout;
mod opencode_adapter;
mod opencode_lifecycle;
mod owner_confirm_guard;
mod owner_confirmation;
mod owner_confirmation_click;
mod owner_wait_vectors;
mod plan_hygiene;
mod plan_hygiene_locked;
mod plan_hygiene_stages;
mod plan_invalid_config;
mod plan_review;
mod planning;
mod planning_conformance;
mod premortem;
mod publication;
mod pull_request_step;
mod rebase;
mod record_stats;
mod related_handoff;
mod relay_approval_log;
mod remote_decision;
mod remote_run;
mod repo_config;
mod report;
mod request_concerns_fixture;
mod restart_stopped_run;
mod resume;
mod retroactive;
mod retroactive_regressions;
mod retroactive_setup;
mod retroactive_steps;
mod retroactive_text;
mod retroactive_vectors;
mod review;
mod review_listed_commands;
mod review_statements;
mod route_pin;
mod run_branch_push;
mod run_conditions;
mod run_hygiene_vectors;
mod run_passes_gate;
mod run_record_vectors;
mod run_settings;
mod run_stats_vectors;
mod run_usage;
mod run_usage_extra;
mod run_writer;
mod runs;
mod second_opinion;
mod serve;
mod serve_native_question;
mod session_learnings;
mod settings;
mod settings_isolation;
mod settle_question_vectors;
mod signals;
mod signals_adapter;
mod signals_harness_judge;
mod start_cleanup;
mod start_context;
mod start_request_relation;
mod step_table_upgrade;
mod step_table_vectors;
mod stop;
mod team_rules;
mod test_command;
mod test_environment;
mod test_first_out_of_scope;
mod test_first_packs;
mod test_scopes;
mod tool_before;
mod typescript_lifecycle;
mod verify;
mod worktree;
