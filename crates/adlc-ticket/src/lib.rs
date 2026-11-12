//! Ticket, spec and approval checks, independent of the workflow engine.
pub mod approval;
mod diff;
mod pattern;
pub mod plan;
pub mod program;
pub mod schema;
pub mod spec;
pub mod ticket;

pub const TICKET_SCHEMA: &str = include_str!("../schema/adlc.ticket-1.schema.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub file: &'static str,
    pub line: Option<usize>,
    pub message: String,
    pub next: String,
}
