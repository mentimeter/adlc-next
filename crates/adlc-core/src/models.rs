//! Read repository model settings for both engine dispatches and provider probes.

use crate::refusal::Refusal;
use adlc_models::ModelsConfig;
use std::path::Path;

pub(crate) fn load(top: &Path) -> Result<ModelsConfig, Refusal> {
    let next = "Fix .adlc/config.json so models uses valid roles, strengths and family/name model ids, then retry.";
    let text = match adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => {
            return Err(Refusal::new(
                "config",
                "Cannot read .adlc/config.json.",
                "Make .adlc/config.json readable, then retry.",
            ));
        }
    };
    ModelsConfig::from_config_json(text.as_deref())
        .map_err(|error| Refusal::new("config", error.to_string(), next))
}
