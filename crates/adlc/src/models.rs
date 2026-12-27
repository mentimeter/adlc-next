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

/// The model settings of the run base `base`: roles, strengths, effort and virtual families.
/// Review and second opinion use these, so a change cannot pick its own reviewer models.
pub(crate) fn load_at_base(top: &Path, base: &str) -> Result<ModelsConfig, Refusal> {
    let text = adlc_review::config::text_at_base(top, base).map_err(|message| {
        Refusal::new(
            "config",
            message,
            "Fix .adlc/config.json on the base branch, then start a new run.",
        )
    })?;
    ModelsConfig::from_config_json(text.as_deref()).map_err(|error| {
        Refusal::new(
            "config",
            format!("{error} (in .adlc/config.json at the run base)"),
            "Fix .adlc/config.json on the base branch so models uses valid roles, strengths and family/name model ids, then start a new run.",
        )
    })
}

/// The model settings that review and second opinion use: those of the run base, with the
/// model that wrote the change as the builder. In a run without a `build` step the main session
/// made the change, so its model is the builder when the harness reported one (contract §7.4,
/// "The model that wrote the change"). Otherwise the configured builder stays.
pub(crate) fn load_for_review(
    top: &Path,
    base: &str,
    state_dir: &Path,
) -> Result<ModelsConfig, Refusal> {
    let config = load_at_base(top, base)?;
    Ok(match main_session_writer(state_dir) {
        Some(model) => config.with_builder(model),
        None => config,
    })
}

/// The session model, when the main session made the change of the run in `state_dir`.
fn main_session_writer(state_dir: &Path) -> Option<adlc_models::ModelId> {
    let steps = crate::state::step_ids(state_dir)?;
    if steps.iter().any(|step| step == "build") {
        return None;
    }
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(state_dir.join("state.json")).ok()?).ok()?;
    adlc_models::ModelId::parse(state["harness"]["sessionModel"].as_str()?).ok()
}
