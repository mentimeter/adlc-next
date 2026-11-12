//! Valid planning files, using the same synthetic fixtures as the planning tests.
use serde_json::{Value, json};
use std::path::Path;

pub const SPEC: &str = include_str!("../../../adlc-ticket/tests/fixtures/specs/good.md");
const TICKET: &str = include_str!("../../../adlc-ticket/tests/fixtures/tickets/good/basic.json");

pub fn write_ticket(repo: &Path, run: &str) {
    let mut ticket: Value = serde_json::from_str(TICKET).unwrap();
    ticket["id"] = json!(run);
    ticket["decisions"] = json!([]);
    let dir = repo.join(".adlc/changes").join(run);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.json"), ticket.to_string()).unwrap();
}

pub fn write_plan(repo: &Path, run: &str) {
    write_ticket(repo, run);
    std::fs::write(repo.join(".adlc/changes").join(run).join("spec.md"), SPEC).unwrap();
}
