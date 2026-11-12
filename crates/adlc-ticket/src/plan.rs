use crate::{Problem, program, spec::Spec};
use serde_json::Value;
use std::path::Path;
pub struct Plan {
    pub ticket: Value,
    pub spec: Spec,
}
pub fn check_plan(_: &Path, _: &str, _: &program::Lookup) -> Result<Plan, Vec<Problem>> {
    todo!()
}
pub fn check_decisions(_: &Plan, _: &Path, _: &[(&str, &str)]) -> Vec<Problem> {
    todo!()
}
