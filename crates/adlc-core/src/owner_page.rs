//! The request params of the confirm kinds that let the owner decide on the core's page what
//! would otherwise need a terminal or a hand-written commit: `remote-decision`, `grant`, `repin`,
//! `move`, `resume` and `remove-stopped-run`.
use crate::refusal::Refusal;
use serde_json::Value;

/// The canonical params of a request of `kind`, or the refusal of the request.
pub fn parse(kind: &str, params: &Value) -> Result<Value, Refusal> {
    match kind {
        crate::remote_page::KIND => crate::remote_page::parse(params),
        crate::grant_page::KIND => crate::grant_page::parse(params),
        crate::repin_page::KIND => crate::repin_page::parse(params),
        crate::move_page::KIND => crate::move_page::parse(params),
        crate::resume_page::KIND => crate::resume_page::parse(params),
        crate::stopped_run_page::KIND => crate::stopped_run_page::parse(params),
        _ => Err(Refusal::new(
            "confirmation-kind",
            "This confirmation kind is not available.",
            "Use a supported confirmation kind.",
        )),
    }
}
