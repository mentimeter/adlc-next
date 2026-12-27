//! Core-owned boundaries and planning context for work already on a branch.
pub mod entry;
pub(crate) mod github_approval;
pub mod intent;
pub(crate) mod local;
pub(crate) mod merged;
pub mod owner;
pub(crate) mod pending;
pub(crate) mod planner;
pub(crate) mod planning_read;
pub(crate) mod rebase;
pub(crate) mod relation;
pub mod repairs;
pub(crate) mod setup;
pub(crate) mod ticket;
