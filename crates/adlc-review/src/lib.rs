//! Checked packet-only reviews and fresh harness handoffs.
pub mod choose;
pub mod config;
pub mod controls;
pub mod dismissal;
pub mod eval;
pub mod eval_harness;
pub mod external;
pub mod findings;
pub mod fix;
pub mod large_files;
pub mod packet;
pub mod pre_review;
pub mod revert;
pub mod reviewers;
pub mod rules;
pub mod run;
pub mod scrub;
pub mod snapshot;
pub mod state;
pub mod step;
pub mod verify;

pub type Result<T> = std::result::Result<T, String>;
