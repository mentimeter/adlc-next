//! Statements and content-addressed evidence in git refs (contract 9).
mod base_failures;
mod base_move;
mod batch;
mod build;
mod chain;
mod close;
mod continued_failure;
mod evidence;
mod feedback_round;
mod flagged;
mod flaky;
mod git;
mod git_deadline;
#[cfg(test)]
mod git_deadline_tests;
mod github;
mod grant;
mod identity;
pub mod ignore_baseline;
mod known_base_failures;
pub mod measure;
mod memo;
mod mutation_off;
mod mutation_tool_error;
mod not_run;
mod object_answer;
mod program;
mod refs;
pub mod release;
mod remote;
pub mod resolution;
mod retroactive;
pub mod review_tags;
pub mod run_data;
pub mod run_folder;
mod scrub;
mod settings;
mod sign;
mod signer;
pub(crate) use adlc_base::sha;
mod statement;
mod tests_review;
mod time;
mod unproven;
mod update_merge;
pub mod visual;
mod waiver;
mod write_batch;
pub use adlc_base::object_id;
pub use adlc_base::{Error, sync_dir, write_atomic};
pub use base_failures::{
    BASE_FAILURES_EVIDENCE, BASE_FAILURES_LOG_BYTES, BASE_FAILURES_SCHEMA, BaseFailedTest,
    BaseFailureCommand, BaseFailures, base_failures_log, built_with_base_failures, failed_on_base,
};
pub use base_move::{
    BASE_MOVE_COMMIT_LIMIT, BASE_MOVE_EVIDENCE, BASE_MOVE_FROZEN_LIMIT, BASE_MOVE_SCHEMA,
    BASE_MOVE_STEP, BaseMoveRecord, FrozenFile, ReplayedCommit, after_base_move,
    base_move_evidence, regular_blobs,
};
pub use build::binary_version;
pub use continued_failure::{
    CONTINUED_FAILURE_EVIDENCE, CONTINUED_FAILURE_REPLY_BYTES, CONTINUED_FAILURE_SCHEMA,
    CONTINUED_FAILURE_STEPS, CONTINUED_FAILURE_SUMMARY_BYTES, CONTINUED_FAILURE_TESTS_LIMIT,
    ContinuedFailure, bounded_text as continued_failure_text, built_with_continued_failure,
    failed_and_continued,
};
pub use feedback_round::{
    FEEDBACK_ROUND_EVIDENCE, FEEDBACK_ROUND_STEP, RESOLUTION_EVIDENCE, RESOLUTION_SCHEMA,
    RESOLUTION_STEP, feedback_round_evidence, reopens, resolution_evidence,
};
pub use mutation_off::{
    MUTATION_OFF_EVIDENCE, MUTATION_OFF_REASON, MUTATION_OFF_SCHEMA, MUTATION_OFF_SOURCES,
    MutationOff,
};
pub use mutation_tool_error::{
    MUTATION_TOOL_ERROR_EVIDENCE, MUTATION_TOOL_ERROR_REASON, MUTATION_TOOL_ERROR_SCHEMA,
    MutationToolError, MutationToolErrorKind, MutationToolErrorStage,
};
pub use not_run::{NotRun, not_run};
pub use tests_review::{
    PreservedBehaviour, TESTS_REVIEW_EVIDENCE, TESTS_REVIEW_SCHEMA, TestsReview,
};
pub use waiver::{WAIVABLE_STEPS, WAIVED_PREFIX, WAIVER_STEP, WaiverTarget, waived, waiver_target};

pub use chain::{
    NewerWriter, NewerWriterEntry, append, append_base_move, append_express, append_feedback_round,
    append_leader, append_local, append_person, append_person_from, append_person_local,
    append_policy, append_waiver, chain_signals, check_chain, check_chain_entries_allowed,
    check_chain_entries_delegated, check_chain_entries_delegated_with_newer,
    check_chain_entries_with_approvals, check_chain_entries_with_express, check_chain_with_express,
    check_statements, checked_chain, closed_tip, closing, entry_signals, eval_tip, newer_writer,
    read_chain, statement_for_gate,
};
pub use close::{
    RULE_OFF_PREFIX, RULE_PACK_PREFIX, close_run, close_run_with_evidence, close_run_with_packs,
    close_run_with_usage,
};
pub use evidence::{
    BaseSync, Namespace, PUBLICATION_PROBE_LIMIT, PublicationProbe, RunBranchPush, UsageCheck,
    UsageError, check_usage, check_usage_entries, fetch_branch_tip, has_origin, in_branch_mirror,
    kept_probe_ref, local_refs, local_refs_live, mirror_clash, mirror_name,
    only_run_data_since_push, origin_head_branch, probe_publication, probe_publication_cache,
    probe_publication_reading, probe_publication_with, publish, publish_plan_branch, publish_to,
    push, push_run_branch, put_evidence, remove_created_refs, set_reviewed, sync_run_branch,
    unreferenced_usage, usage_bytes_safe,
};
pub use retroactive::{retroactive_bytes, retroactive_digest};
/// The evidence name of a statement whose broad tests CI runs (contract §9, "Broad tests
/// evidence").
pub const BROAD_TESTS_EVIDENCE: &str = "broad-tests";
/// The schema of the `broad-tests` evidence.
pub const BROAD_TESTS_SCHEMA: &str = "adlc.broad-tests/1";
/// The evidence name of the resolved `test.selection: "auto"` of a check (contract §9, "Test
/// selection evidence").
pub const TEST_SELECTION_EVIDENCE: &str = "test-selection";
/// The schema of the `test-selection` evidence.
pub const TEST_SELECTION_SCHEMA: &str = "adlc.test-selection/1";
pub use adlc_base::program::{KEEP_IGNORE_FILES, untracked_paths};
pub use adlc_base::{lower_hex, sha256, shard};
pub use flagged::crlf_checkout;
pub use flaky::{
    FLAKY_EVIDENCE, FLAKY_LOG_BYTES, FLAKY_SCHEMA, FlakyEvidence, FlakyRerun, flaky_log,
    read_evidence,
};
pub use git::{DefaultBase, SET_HEAD, default_base, local_commit_ref, subject, untracked};
pub use git_deadline::{
    git_deadline, git_deadline_expired, git_output, git_output_limited, git_output_untimed,
    set_git_deadline, with_git_deadline,
};
pub use github::{
    GitHub, RATE_LIMIT_MESSAGE, Secret, artifact_file_stem, artifact_path_segment,
    valid_artifact_name,
};
pub use grant::{
    GRANT_NAMESPACE, REMOTE_NAMESPACE, STANDING_GRANT_REF, StoredGrant, grant_commit, grant_ref,
    read_grant, sign_remote_decision, verify_grant_signature, verify_remote_signature, write_grant,
};
pub use identity::*;
pub use known_base_failures::{
    KNOWN_BASE_FAILURES_EVIDENCE, KNOWN_BASE_FAILURES_LOG_BYTES, KNOWN_BASE_FAILURES_SCHEMA,
    KnownBaseFailure, KnownBaseFailureCommand, KnownBaseFailures, built_with_known_base_failures,
};
#[cfg(feature = "test-trace")]
#[doc(hidden)]
pub use memo::request_resource_counts;
/// Reuses successful immutable object reads within this thread's request scope.
pub use memo::{
    check_boundary, empty_tree_id, linear_ancestry, note_object_format, once_per_request,
    reset_request_reads, reuse_ancestry, reuse_blob_bytes, reuse_commit, reuse_layout,
    reuse_layout_read, reuse_merge_base, reuse_object_git, reuse_object_output, reuse_object_reads,
    reuse_remotes,
};
pub use program::{
    CheckoutSettings, GitReader, gh_auth_command, gh_read_command, git_checkout_command,
    git_publish_command, git_read_command, git_write_command, local_url, owner_only_group,
    publication_programs, signing_programs,
};
pub use refs::{GitRun, batched_rev, git_runs, reuse_ref};
pub use remote::{
    DECISION_FILE, ListedDecision, RemoteLearnRefs, SIGNATURE_FILE, countersign_ref,
    fetch_origin_branch, fetch_origin_chain, fetch_record_refs, fetch_remote_decisions,
    list_remote_decisions, list_remote_learn_refs, origin_default_branch, publish_countersignature,
    push_ref, push_remote_decision, read_remote_decision, record_ref, remote_decision_ref,
    resolve_ref, valid_name as valid_remote_decision_name, write_remote_decision,
};
pub use run_data::Change;
pub use scrub::{known_from_env, labelled_known_from_env, scrub, scrub_with_kinds, scrub_wrapped};
pub use settings::{
    Settings, delegated_signers_allowed, delegated_signers_allowed_in, signing_settings,
};
pub use sign::{
    ApprovalSource, Approver, actor, approval_source, approver, eval_public_key, explicit_actor,
    has_signature, signature_header, signature_shaped, signed_or_fell_back, signing_fell_back,
    take_signing_fallback, validate_eval_key, windows_path,
};
pub use signer::{
    Delegation, MAX_SIGNER_DELEGATIONS, SIGNER_DELEGATIONS_EVIDENCE, SIGNER_FILE, delegable,
    delegated_outcome, delegation_for_signer, fetch_origin_signer, generate_run_key,
    judge_delegated, judging_delegation, publish_signer, run_public_key, signed_by, signer_ref,
    valid_signer_key,
};
pub use statement::*;
pub use unproven::{UNPROVEN_EVIDENCE, UNPROVEN_SCHEMA, UnprovenTests};
pub use update_merge::{clean_merge_with_base, is_update_merge};
/// The evidence of a `review` or `second-opinion` statement that lists the paths of its
/// fixes: `{"schema": FIX_PATHS_SCHEMA, "paths": [...], "fixes": [...]}`, each repository path
/// outside run data that a fix of the step changed, and one record for each fix.
pub const FIX_PATHS_EVIDENCE: &str = "fix-paths";
/// The schema of [`FIX_PATHS_EVIDENCE`].
pub const FIX_PATHS_SCHEMA: &str = "adlc.fix-paths/1";
/// The evidence that an older core wrote with the `fix-review` mark: `{"schema":
/// FIX_REVIEW_SCHEMA, "paths": [...]}`.
pub const FIX_REVIEW_EVIDENCE: &str = "fix-review";
/// The schema of [`FIX_REVIEW_EVIDENCE`].
pub const FIX_REVIEW_SCHEMA: &str = "adlc.fix-review/1";
/// The evidence of a `review` or `second-opinion` statement that lists the paths of the
/// findings that its verifier confirmed: `{"schema": CONFIRMED_FINDINGS_SCHEMA, "paths": [...]}`.
pub const CONFIRMED_FINDINGS_EVIDENCE: &str = "confirmed-findings";
/// The schema of [`CONFIRMED_FINDINGS_EVIDENCE`].
pub const CONFIRMED_FINDINGS_SCHEMA: &str = "adlc.confirmed-findings/1";
/// The prefix of the evidence name that records a `review` or `second-opinion` statement's
/// `review.autofix` level, such as `review-autofix:medium`. Its digest pins
/// `{"schema": AUTOFIX_SCHEMA, "level": "<level>"}`.
pub const AUTOFIX_EVIDENCE: &str = "review-autofix:";
/// The schema of [`AUTOFIX_EVIDENCE`].
pub const AUTOFIX_SCHEMA: &str = "adlc.review-autofix/1";
/// Current statement timestamp in UTC.
pub fn timestamp() -> String {
    time::now()
}

/// Renders Unix seconds as a UTC timestamp.
pub fn timestamp_at(seconds: u64) -> String {
    time::format_utc(seconds)
}
