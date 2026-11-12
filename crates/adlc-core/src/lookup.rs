//! The run store seen through its sessions (contract 8): the core's side of
//! [`RunLookup`], so a subagent is held to the step of the session that holds
//! the run.
//!
//! The trait lives in `adlc-paths`, which does not know the core. The core
//! depends on it and implements the trait here, over the state on disk.

use crate::git::Repo;
use crate::state;
use crate::steps::StepTable;
use adlc_paths::config;
use adlc_paths::decide::{RunLookup, StepContext};

/// The only harness the path rules support.
const HARNESS: &str = "opencode";

/// Looks runs up in the store of `repo`, for one call.
///
/// The harness names the parent of the calling session on the request. The
/// core also reads the links it recorded on earlier calls, so a subagent of a
/// subagent is followed up to the session that holds the run.
pub struct StoreLookup<'a> {
    repo: &'a Repo,
    table: &'a StepTable,
    session: &'a str,
    parent: Option<&'a str>,
}

impl<'a> StoreLookup<'a> {
    pub fn new(
        repo: &'a Repo,
        table: &'a StepTable,
        session: &'a str,
        parent: Option<&'a str>,
    ) -> Self {
        Self {
            repo,
            table,
            session,
            parent,
        }
    }
}

impl RunLookup for StoreLookup<'_> {
    fn parent_of(&self, session: &str) -> Option<String> {
        if session == self.session
            && let Some(parent) = self.parent
        {
            return Some(parent.to_string());
        }
        state::parent_of(&self.repo.common_dir, session)
    }

    fn step_of(&self, session: &str) -> Option<StepContext> {
        let run = state::find_open_run_of(&self.repo.common_dir, session)?;
        let step = self.table.steps().get(run.open)?;
        // An unreadable config holds no patterns, so fewer paths are allowed.
        let harness_owned = config::load_harness_owned(&self.repo.top).unwrap_or_default();
        Some(StepContext {
            harness: HARNESS.to_string(),
            root: self.repo.top.to_string_lossy().into_owned(),
            step: step.id.to_string(),
            may_write: step.may_write_for(&run.run),
            frozen: Vec::new(),
            harness_owned,
        })
    }
}
