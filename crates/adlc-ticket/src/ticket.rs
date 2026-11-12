use crate::Problem;
use serde_json::Value;
use std::{io, path::Path};
#[derive(Debug, Clone)]
pub struct Decision {
    pub id: String,
    pub question: String,
    pub answer: String,
    pub by: String,
    pub spec_section: Option<String>,
    pub no_change: bool,
}
pub fn load(_: &Path, _: &str) -> Result<Value, Vec<Problem>> {
    todo!()
}
pub fn decisions(_: &Value) -> Vec<Decision> {
    todo!()
}
pub fn record_answer(_: &Path, _: &str, _: &str, _: &str) -> io::Result<bool> {
    todo!()
}
