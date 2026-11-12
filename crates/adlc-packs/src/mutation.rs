use crate::{PackError, manifest::Pack};
use adlc_mutator::Mutator;
use std::path::Path;
pub fn load_dir(_: &Path) -> Result<(Pack, Mutator), PackError> {
    Err(PackError::new("not implemented", "Implement the loader."))
}
pub fn builtin(_: &str) -> Result<Mutator, PackError> {
    Err(PackError::new("not implemented", "Implement the loader."))
}
