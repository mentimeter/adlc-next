//! The path rules of adlc-next (contract section 8, issue #3): which files a
//! step may write, which are protected, and the `tool-before` check that answers
//! `allow` or `deny` for one tool call.
//!
//! The pieces, from the bottom up:
//!
//! - [`glob`]: the matcher for `mayWrite`, protected and harness-owned patterns;
//! - [`normalise`]: turns a path from a tool call into a path relative to the
//!   repository root, or says it is outside;
//! - [`resolve`]: follows symlinks when the repository exists on disk;
//! - [`tools`], [`patch`] and [`shell`]: find the files a tool call writes;
//! - `read_only`: proves that a line with substitutions or loops only reads;
//! - [`config`]: reads the harness-owned patterns from `.adlc/config.json`;
//! - [`scratchpad`]: the harness's per-session notes folder outside the repository;
//! - `verbatim`: compares the `\\?\` and plain spellings of a Windows path;
//! - [`restore`]: the one restore that a pending review refusal asks for;
//! - [`focus_markers`]: the focus and skip marker match of the guard and `done`;
//! - [`decide`]: puts it together into [`decide::Decision`];
//! - [`conformance`]: the reply of `adlc-next conformance glob` and
//!   `adlc-next conformance tool-before`, one input line at a time.

mod broad;
#[cfg(unix)]
mod carry;
pub mod config;
pub mod conformance;
pub mod decide;
mod eval_folders;
pub mod focus_markers;
pub mod glob;
pub mod normalise;
mod object_id;
pub mod patch;
pub mod path_prefix;
pub mod quote;
mod read_only;
mod resolve;
pub mod restore;
pub mod run_files;
pub mod scratchpad;
mod session_actions;
pub mod shell;
mod staged;
pub mod switched_copy;
pub mod tools;
mod verbatim;
