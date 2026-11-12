use crate::MutatorError;
use serde::Deserialize;
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Substitute {
    pub pattern: String,
    pub replacement: String,
    #[serde(default)]
    pub all: bool,
}
pub fn apply(_: &str, _: &Substitute) -> Result<Vec<String>, MutatorError> {
    Err(MutatorError::new("not implemented"))
}
