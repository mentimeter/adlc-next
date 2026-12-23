//! Request-local deadlines and the Git runner that keeps request-level ref answers.
pub use adlc_base::git_deadline::{
    git_deadline, git_deadline_expired, set_git_deadline, with_git_deadline,
};
use std::io;
use std::process::{Command, Output};

/// The one way to run git with optional stdin and the request deadline.
pub fn git_output(command: &mut Command, input: &[u8]) -> io::Result<Output> {
    let _refs = crate::git_runs(command);
    if input.is_empty()
        && let Some(output) = crate::refs::verify_answer(command)
    {
        return Ok(output);
    }
    adlc_base::git_deadline::run_git(command, input, None, git_deadline())
}

/// Like [`git_output`], but never cut off by the request deadline.
pub fn git_output_untimed(command: &mut Command, input: &[u8]) -> io::Result<Output> {
    let _refs = crate::git_runs(command);
    if input.is_empty()
        && let Some(output) = crate::refs::verify_answer(command)
    {
        return Ok(output);
    }
    adlc_base::git_deadline::run_git(command, input, None, None)
}

/// Like [`git_output`], but stops reading once stdout holds more than `limit` bytes.
pub fn git_output_limited(command: &mut Command, input: &[u8], limit: usize) -> io::Result<Output> {
    let _refs = crate::git_runs(command);
    if input.is_empty()
        && let Some(output) = crate::refs::verify_answer(command)
    {
        return Ok(output);
    }
    adlc_base::git_deadline::run_git(command, input, Some(limit), git_deadline())
}
