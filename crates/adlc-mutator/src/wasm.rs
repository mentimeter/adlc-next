use crate::MutatorError;
pub fn inspect(_: &[u8]) -> Result<String, MutatorError> {
    Err(MutatorError::new("not implemented"))
}
