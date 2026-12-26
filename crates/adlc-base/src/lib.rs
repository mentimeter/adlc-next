//! Shared primitives of adlc-next: errors, digests, atomic writes, run-folder names and the
//! hardened Git reader that the lower crates use.

mod atomic;
pub mod clock;
mod error;
pub mod git_deadline;
mod object_id;
#[cfg(unix)]
mod private_group;
mod process_tree;
pub mod program;
pub mod run_data;
pub mod run_folder;
pub mod sha;
pub mod statement;

pub use atomic::{sync_dir, write_atomic};
pub use error::Error;
pub use git_deadline::{
    git_deadline, git_deadline_expired, git_output, git_output_limited, git_output_untimed,
    run_git, set_git_deadline, with_git_deadline,
};
pub use object_id::object_id;
pub use program::{
    CheckoutSettings, GitReader, crlf_checkout, git_read_command, owner_only_group, untracked,
};
pub use program::{
    ConfigStamp, Kept, config_stamp, request_reads_begin, request_reads_boundary, request_reads_end,
};
pub use sha::digest as sha256;
pub use sha::lower_hex;
pub use sha::shard;
pub use statement::{
    APPROVAL_SCHEMA_EVIDENCE, ApprovalEvidence, EvidenceRef, REMOTE_DECISION_EVIDENCE,
    SETTLE_ANSWER_EVIDENCE, SETTLE_ANSWERS, approval_evidence,
};
