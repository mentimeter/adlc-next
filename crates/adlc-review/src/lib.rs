//! Checked packet-only reviews and fresh harness handoffs.
pub mod calibration;
pub mod choose;
pub mod config;
pub mod controls;
pub mod dismissal;
pub mod eval;
pub mod eval_harness;
pub mod external;
pub mod finding_rules;
pub mod findings;
pub mod fix;
pub mod fix_review;
pub mod large_files;
pub mod packet;
pub mod pass_on_base;
pub mod pre_review;
pub mod revert;
pub mod reviewers;
pub mod rules;
pub mod run;
pub mod scrub;
pub mod snapshot;
pub mod state;
pub mod step;
pub mod stopped;
pub mod verify;

pub type Result<T> = std::result::Result<T, String>;

/// The sentence of the builder and planner briefs and the reviewer, verifier and fixer
/// packets (contract §4, "No evidence files"): the agent follows only the core, never another agent lifecycle that the
/// repository holds, and saves no evidence files.
#[macro_export]
macro_rules! core_only {
    () => {
        "Follow only the core's briefs and packets, not other agent lifecycles; save no evidence files."
    };
}
