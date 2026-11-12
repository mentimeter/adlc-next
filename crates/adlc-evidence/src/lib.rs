//! Statements and content-addressed evidence in git refs (contract 9).
mod chain;
mod close;
mod evidence;
mod git;
mod sha;
mod sign;
mod statement;
mod time;

pub use chain::{append, check_chain, read_chain};
pub use close::close_run;
pub use evidence::{push, put_evidence, set_reviewed};
pub use git::subject;
pub use sha::shard;
pub use statement::*;
