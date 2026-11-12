//! The repository settings the path rules read: `.adlc/config.json`.

use std::fmt;
use std::path::Path;

/// The key of the harness-owned patterns in `.adlc/config.json`.
pub const HARNESS_OWNED_KEY: &str = "harnessOwned";

/// A problem in `.adlc/config.json`. The message names the file and the fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

/// The harness-owned patterns in the text of the config file; `None` is a
/// missing file.
pub fn harness_owned(config_json: Option<&str>) -> Result<Vec<String>, ConfigError> {
    todo!("issue #3")
}

/// The harness-owned patterns of the repository at `root`.
pub fn load_harness_owned(root: &Path) -> Result<Vec<String>, ConfigError> {
    todo!("issue #3")
}
