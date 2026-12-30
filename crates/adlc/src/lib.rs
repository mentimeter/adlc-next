//! The workflow, the rules and every check of `adlc-next`. Harness adapters only forward.

pub mod adlc_scratch;
mod adlc_update;
mod adoption;
mod advisories;
mod advisory_step;
mod affected_tests;
mod agent_question;
mod answer_choice;
mod approval_request;
pub mod approve;
pub mod auto_update;
pub mod away;
pub mod base_ci;
pub mod base_move;
mod base_tests;
mod blocker_report;
mod branch_rename;
pub mod build_info;
mod build_notice;
mod build_steps;
mod chat_approval;
mod check_times;
pub(crate) mod ci_tests;
pub mod claude_code;
pub mod claude_install;
pub mod claude_mcp;
pub mod cli_support;
mod commit_subjects;
pub mod completion;
mod confirm;
pub mod conformance;
pub mod curl;
pub mod dashboard;
mod decision_judge;
mod dispatch_state;
mod dispatch_titles;
mod dispatch_wait;
pub mod doctor;
pub mod doctor_view;
mod done_cancel;
mod done_liveness;
mod done_running;
pub mod engine;
pub mod feedback;
mod file_lock;
mod file_reconcile;
mod fix_delta;
pub mod format_probe;
pub mod formatter_ignore;
mod forward;
pub mod git;
pub mod github_token;
pub mod grant;
pub mod grant_page;
mod handoff;
mod handoff_files;
pub mod harness_setup;
pub mod host_load;
pub mod human_output;
pub mod ids;
mod ignore_baseline;
mod ignored_prose;
pub mod init;
pub mod issue_done_when;
pub mod iterm_icon;
pub mod kept_build;
pub mod kept_forward;
pub mod launch_env;
mod leader_answer;
pub mod learn;
pub(crate) mod level_history;
mod links;
pub mod listeners;
pub mod long_chat;
pub mod lookup;
pub mod lower_bound;
pub mod manual_checks;
pub mod measure_replay;
mod measure_step;
pub mod measure_verb;
pub mod model_proposals;
mod models;
pub mod move_page;
mod mutant_leftover;
mod mutation_explanations;
mod named_issue;
pub mod native_question;
mod next_step;
pub mod node_version;
mod openchamber;
pub(crate) mod owner_check;
mod owner_message;
pub mod owner_page;
pub(crate) mod owner_waits;
mod path_text;
mod phase_intro;
mod plan_diagram;
mod plan_hygiene;
#[cfg(test)]
mod plan_hygiene_tests;
mod plan_route;
pub mod planning;
mod practice_records;
pub mod premortem_step;
mod prompt_approval;
pub mod proxy_answer;
mod publication;
pub mod pull_request_step;
mod rebase;
mod recommended;
pub mod record_stats;
pub mod refusal;
pub mod related_handoff;
mod release_advisories;
pub mod remote_decision;
pub mod remote_page;
mod remote_run;
mod removal_step;
pub mod reopen;
pub mod reopen_page;
pub mod repeat_failure;
pub mod repin;
pub mod repin_page;
pub mod report;
pub mod repository_check_proposals;
mod resolution_round;
pub mod restack;
mod restart;
pub mod resume;
pub mod resume_page;
pub mod retroactive;
pub mod review_eval;
mod review_findings;
mod review_revert;
pub mod review_step;
mod round_scope;
#[cfg(test)]
mod round_trip_tests;
pub mod routes;
pub mod run_attention;
mod run_config;
mod run_documents;
mod run_merge;
pub mod run_models;
pub mod run_record;
pub mod run_settings;
mod run_signer;
pub mod run_stats;
pub mod run_usage;
pub mod runs;
pub mod second_opinion_step;
pub mod serve;
pub mod serve_orphans;
pub mod session_learnings;
mod session_title;
pub mod settings;
pub mod settle_question;
mod shell_profile;
pub mod signing;
mod stale_adlc;
mod start_context;
pub mod start_goal;
pub mod state;
pub mod stats;
pub mod steps;
pub mod stop;
pub(crate) mod stop_point;
pub mod stopped_run_page;
mod team_review;
#[cfg(all(feature = "fixture-tables", debug_assertions))]
mod test_limits;
pub mod test_report;
mod timing;
mod trusted_setup;
pub mod typical_times;
mod uninstall_binary;
mod unplanned_media;
mod unresolved;
pub mod update;
pub mod update_preview;
mod update_settings;
pub mod verify_release;
mod visual_step;
pub mod waive;
pub mod worktree;
pub mod writer;

mod approver;
mod human_gates;
mod settle;
mod statements;

#[cfg(test)]
mod test_advance;
#[cfg(test)]
mod testutil;

/// Returns the version of this crate, as set in its `Cargo.toml`.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_the_manifest() {
        assert_eq!(version(), "0.1.0-alpha.7");
    }
}
pub mod eval;
pub mod saved_names;
pub mod signals;
mod test_command;
mod tool_bins;
mod tool_ignore;
