//! Rule packs that a repository chooses in `.adlc/config.json` `packs` (§11.2).
//!
//! The core reads the choice from the config of the run base, so a change cannot switch off
//! the checks that judge it. A config without `packs` gets the recommended set. An opt-in pack,
//! such as `storybook` or `visual-check`, is never in the recommended set.
use crate::{PackError, manifest, storybook, visual_check};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::OnceLock};

/// The schema of the certificate evidence for one active pack.
pub const PACK_EVIDENCE_SCHEMA: &str = "adlc.rule-pack/1";
/// The name prefix of that certificate evidence.
pub const PACK_EVIDENCE_PREFIX: &str = adlc_evidence::RULE_PACK_PREFIX;

const ACCESSIBILITY: &[u8] = include_bytes!("../../adlc-review/rule-packs/accessibility.md");

/// One built-in rule pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RulePack {
    pub id: String,
    /// `sha256:<hex>` of the pack's data bytes.
    pub digest: String,
    /// The rule ids that `packs.off` can name, without the pack prefix.
    pub rules: BTreeSet<String>,
    /// An opt-in pack is off unless `packs.use` names it. It is not in the recommended set.
    pub opt_in: bool,
}

/// Where the choice came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The config has no `packs` key.
    Recommended,
    /// The config sets `packs`.
    Config,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Recommended => "recommended",
            Source::Config => "config",
        }
    }
}

/// One rule that `packs.off` turns off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleOff {
    /// `<pack>/<rule-id>`.
    pub rule: String,
    pub reason: String,
}

/// The rule packs of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub source: Source,
    /// Active packs, sorted by id.
    pub packs: Vec<RulePack>,
    /// Rules turned off, sorted by rule.
    pub off: Vec<RuleOff>,
    /// External packs of `packs.external`, sorted by id (§11.2, "External rule packs").
    pub external: Vec<crate::external::External>,
    /// The `packs.storybook` settings, when `storybook` is active.
    pub storybook: Option<storybook::Settings>,
    /// The `packs.visual-check` settings, when `visual-check` is active.
    pub visual_check: Option<visual_check::Settings>,
}

fn digest(bytes: &[u8]) -> String {
    format!(
        "sha256:{}",
        adlc_evidence::lower_hex(&Sha256::digest(bytes))
    )
}

fn asset_error(message: String) -> PackError {
    PackError::new(
        message,
        "Restore the built-in pack assets or reinstall the core, then repeat the request.",
    )
}

/// Every built-in rule pack, sorted by id.
///
/// - `accessibility`: the accessibility review prose.
/// - `<language>-lint`: the lint rule data of each built-in language pack.
/// - `storybook`: the opt-in story checks.
/// - `visual-check`: the opt-in screenshot comparison.
pub fn builtin() -> Result<&'static [RulePack], PackError> {
    static PACKS: OnceLock<Result<Vec<RulePack>, PackError>> = OnceLock::new();
    PACKS
        .get_or_init(|| {
            let mut packs = vec![RulePack {
                id: "accessibility".into(),
                digest: digest(ACCESSIBILITY),
                rules: BTreeSet::new(),
                opt_in: false,
            }];
            for pack in manifest::builtin()? {
                for check in &pack.static_checks {
                    let Some(file) = &check.lint else { continue };
                    let bytes = manifest::builtin_file(&pack.id, file).ok_or_else(|| {
                        asset_error(format!("Pack `{}` has no embedded `{file}`.", pack.id))
                    })?;
                    let data: Value = serde_json::from_slice(bytes).map_err(|e| {
                        asset_error(format!("Pack `{}` has invalid `{file}`: {e}.", pack.id))
                    })?;
                    let mut rules = BTreeSet::new();
                    for rule in data["rules"].as_array().into_iter().flatten() {
                        let id = rule["id"].as_str().ok_or_else(|| {
                            asset_error(format!("A rule in `{}/{file}` has no id.", pack.id))
                        })?;
                        rules.insert(id.to_owned());
                    }
                    packs.push(RulePack {
                        id: format!("{}-lint", pack.id),
                        digest: digest(bytes),
                        rules,
                        opt_in: false,
                    });
                }
            }
            packs.push(RulePack {
                id: storybook::ID.into(),
                digest: digest(storybook::DATA),
                rules: storybook::defaults()?.rules.clone(),
                opt_in: true,
            });
            packs.push(RulePack {
                id: visual_check::ID.into(),
                digest: digest(visual_check::DATA),
                rules: visual_check::defaults()?.rules.clone(),
                opt_in: true,
            });
            packs.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(packs)
        })
        .as_deref()
        .map_err(Clone::clone)
}

/// The ids of the recommended set. It holds every built-in pack that is not opt-in, so a
/// repository without pack config keeps every check that the core had before packs could be
/// chosen, and gets no opt-in check that it did not ask for.
pub fn recommended() -> Result<Vec<String>, PackError> {
    Ok(builtin()?
        .iter()
        .filter(|pack| !pack.opt_in)
        .map(|pack| pack.id.clone())
        .collect())
}

fn config_error(message: impl Into<String>, next: impl Into<String>) -> PackError {
    PackError::new(format!(".adlc/config.json: {}", message.into()), next)
}

const SHAPE: &str = "Set packs to {\"use\": [built-in pack ids], \"off\": [{\"rule\": \"<pack>/<rule-id>\", \"reason\": \"<why>\"}], \"storybook\": {settings when storybook is in use}, \"visual-check\": {settings when visual-check is in use}}, or remove packs to use the recommended set, then repeat the request.";

/// Read and check the `packs` key of config bytes, with every rule of §11.2.
///
/// This reader accepts every valid shape. [`choice`] adds the limits of this version.
pub fn parse(config: Option<&str>) -> Result<Choice, PackError> {
    let builtin = builtin()?;
    let recommended = || Choice {
        source: Source::Recommended,
        packs: builtin
            .iter()
            .filter(|pack| !pack.opt_in)
            .cloned()
            .collect(),
        off: vec![],
        external: vec![],
        storybook: None,
        visual_check: None,
    };
    let Some(text) = config else {
        return Ok(recommended());
    };
    let value: Value = serde_json::from_str(text)
        .map_err(|e| config_error(format!("Invalid JSON: {e}."), SHAPE))?;
    let Some(packs) = value.as_object().and_then(|object| object.get("packs")) else {
        if value.is_object() {
            return Ok(recommended());
        }
        return Err(config_error("Expected an object.", SHAPE));
    };
    let packs = packs
        .as_object()
        .ok_or_else(|| config_error("packs must be an object.", SHAPE))?;
    if let Some(key) = packs.keys().find(|key| {
        !["use", "off", "external", storybook::ID, visual_check::ID].contains(&key.as_str())
    }) {
        return Err(config_error(format!("Unknown key `packs.{key}`."), SHAPE));
    }
    let known = builtin
        .iter()
        .map(|pack| pack.id.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let used = packs
        .get("use")
        .ok_or_else(|| config_error("packs needs a `use` list.", SHAPE))?
        .as_array()
        .ok_or_else(|| config_error("packs.use must be a list of pack ids.", SHAPE))?;
    let mut ids = BTreeSet::new();
    for id in used {
        let id = id
            .as_str()
            .ok_or_else(|| config_error("packs.use must be a list of pack ids.", SHAPE))?;
        if !builtin.iter().any(|pack| pack.id == id) {
            return Err(config_error(
                format!("Unknown pack `{id}` in packs.use."),
                format!("Use only built-in packs ({known}), then repeat the request."),
            ));
        }
        if !ids.insert(id) {
            return Err(config_error(
                format!("Pack `{id}` is in packs.use more than once."),
                "Name each pack once in packs.use, then repeat the request.",
            ));
        }
    }
    let mut active: Vec<RulePack> = builtin
        .iter()
        .filter(|pack| ids.contains(pack.id.as_str()))
        .cloned()
        .collect();
    let settings = match (packs.get(storybook::ID), ids.contains(storybook::ID)) {
        (None, false) => None,
        (Some(_), false) => {
            return Err(config_error(
                "packs.storybook is set, but packs.use does not name `storybook`.",
                "Add `storybook` to packs.use to turn the pack on, or remove packs.storybook, then repeat the request.",
            ));
        }
        (None, true) => {
            return Err(config_error(
                "packs.use names `storybook`, but packs.storybook is not set.",
                "Set packs.storybook.build to the command that builds your stories, such as `npm run build-storybook`, then repeat the request.",
            ));
        }
        (Some(value), true) => Some(storybook::parse(value)?),
    };
    if let Some(settings) = &settings {
        // The pack digest also covers the repository's commands and globs.
        let mut bytes = storybook::DATA.to_vec();
        bytes.push(0);
        bytes.extend(settings.to_json().to_string().as_bytes());
        for pack in active.iter_mut().filter(|pack| pack.id == storybook::ID) {
            pack.digest = digest(&bytes);
        }
    }
    let visual = match (packs.get(visual_check::ID), ids.contains(visual_check::ID)) {
        (None, false) => None,
        (Some(_), false) => {
            return Err(config_error(
                "packs.visual-check is set, but packs.use does not name `visual-check`.",
                "Add `visual-check` to packs.use to turn the pack on, or remove packs.visual-check, then repeat the request.",
            ));
        }
        (None, true) => {
            return Err(config_error(
                "packs.use names `visual-check`, but packs.visual-check is not set.",
                "Set packs.visual-check to its capture settings, or to {} to record that no capture is set, then repeat the request.",
            ));
        }
        (Some(value), true) => Some(visual_check::parse(value, settings.is_some())?),
    };
    if let Some(visual) = &visual {
        // The pack digest also covers the repository's capture commands and tolerance.
        let mut bytes = visual_check::DATA.to_vec();
        bytes.push(0);
        bytes.extend(visual.to_json().to_string().as_bytes());
        for pack in active.iter_mut().filter(|pack| pack.id == visual_check::ID) {
            pack.digest = digest(&bytes);
        }
    }
    let mut off = Vec::new();
    let entries = match packs.get("off") {
        None => &Vec::new(),
        Some(entries) => entries
            .as_array()
            .ok_or_else(|| config_error("packs.off must be a list.", SHAPE))?,
    };
    for entry in entries {
        let fields = entry.as_object().ok_or_else(|| {
            config_error(
                "Each packs.off entry must be an object with rule and reason.",
                SHAPE,
            )
        })?;
        if let Some(key) = fields
            .keys()
            .find(|key| !["rule", "reason"].contains(&key.as_str()))
        {
            return Err(config_error(
                format!("Unknown key `{key}` in a packs.off entry."),
                SHAPE,
            ));
        }
        let rule = fields["rule"].as_str().unwrap_or_default();
        let Some((pack_id, rule_id)) = rule.split_once('/') else {
            return Err(config_error(
                format!("packs.off rule `{rule}` must be `<pack>/<rule-id>`."),
                SHAPE,
            ));
        };
        let Some(pack) = active.iter().find(|pack| pack.id == pack_id) else {
            return Err(config_error(
                format!(
                    "packs.off rule `{rule}` names pack `{pack_id}`, which is not in packs.use."
                ),
                "Turn off rules only of packs in packs.use, then repeat the request.",
            ));
        };
        if !pack.rules.contains(rule_id) {
            return Err(config_error(
                format!("Pack `{pack_id}` has no rule `{rule_id}`."),
                format!(
                    "Name a rule of `{pack_id}` in packs.off, such as `{pack_id}/{}`, then repeat the request.",
                    pack.rules.iter().next().map_or("<rule-id>", String::as_str)
                ),
            ));
        }
        let reason = fields
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        if !adlc_lint::reason_valid(reason) {
            return Err(config_error(
                format!("packs.off rule `{rule}` needs a reason."),
                "Give a reason of at least four meaningful words and twenty characters that says why the rule does not fit, then repeat the request.",
            ));
        }
        if off.iter().any(|done: &RuleOff| done.rule == rule) {
            return Err(config_error(
                format!("packs.off names rule `{rule}` more than once."),
                "Name each rule once in packs.off, then repeat the request.",
            ));
        }
        off.push(RuleOff {
            rule: rule.into(),
            reason: reason.into(),
        });
    }
    off.sort_by(|a, b| a.rule.cmp(&b.rule));
    let external = match packs.get("external") {
        None => vec![],
        Some(entries) => {
            let ids: Vec<&str> = builtin.iter().map(|pack| pack.id.as_str()).collect();
            crate::external::parse_refs(entries, &ids)?
                .into_iter()
                .map(|config| crate::external::External {
                    config,
                    state: crate::external::Loaded::Unread,
                })
                .collect()
        }
    };
    Ok(Choice {
        source: Source::Config,
        packs: active,
        off,
        external,
        storybook: settings,
        visual_check: visual,
    })
}

/// Read the `packs` choice of config bytes for a run.
///
/// Not built yet: turning a built-in pack off, and turning off one rule. Until the checks
/// honour them, this version refuses both, so a run never claims fewer checks than it ran.
pub fn choice(config: Option<&str>) -> Result<Choice, PackError> {
    let choice = parse(config)?;
    if let Some(missing) = builtin()?
        .iter()
        .filter(|pack| !pack.opt_in)
        .find(|pack| !choice.packs.iter().any(|active| active.id == pack.id))
    {
        return Err(config_error(
            format!(
                "packs.use leaves out `{}`. This version cannot turn a built-in pack off yet.",
                missing.id
            ),
            format!(
                "Add `{}` to packs.use, or remove packs to use the recommended set, then repeat the request.",
                missing.id
            ),
        ));
    }
    if let Some(entry) = choice.off.first() {
        return Err(config_error(
            format!(
                "packs.off turns off `{}`. This version cannot turn off one rule yet.",
                entry.rule
            ),
            "Remove the packs.off entries, then repeat the request.",
        ));
    }
    Ok(choice)
}

impl Choice {
    /// The certificate evidence: one `(name, JSON)` pair for each built-in pack and each
    /// external pack, by id. A refused external pack has an entry that names the reason.
    pub fn evidence(&self) -> Vec<(String, Value)> {
        let mut records: Vec<(String, Value)> = self
            .packs
            .iter()
            .map(|pack| {
                (
                    format!("{PACK_EVIDENCE_PREFIX}{}", pack.id),
                    json!({
                        "schema": PACK_EVIDENCE_SCHEMA,
                        "pack": pack.id,
                        "digest": pack.digest,
                        "source": self.source.as_str(),
                    }),
                )
            })
            .collect();
        records.extend(
            self.external
                .iter()
                .map(crate::external::External::evidence),
        );
        records.sort_by(|a, b| a.0.cmp(&b.0));
        records
    }

    /// The notices of refused external packs, for `doctor` and the run.
    pub fn notices(&self) -> Vec<String> {
        self.external
            .iter()
            .filter_map(crate::external::External::notice)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_packs_are_sorted_and_have_digests() {
        let packs = builtin().unwrap();
        let ids: Vec<_> = packs.iter().map(|pack| pack.id.clone()).collect();
        // The accessibility prose, one `<language>-lint` pack per language pack with lint data,
        // and the opt-in storybook and visual-check packs.
        let mut expected = vec![
            "accessibility".to_owned(),
            "storybook".to_owned(),
            "visual-check".to_owned(),
        ];
        for pack in manifest::builtin().unwrap() {
            if pack.static_checks.iter().any(|check| check.lint.is_some()) {
                expected.push(format!("{}-lint", pack.id));
            }
        }
        expected.sort();
        assert_eq!(ids, expected);
        assert!(ids.len() > 1, "{ids:?}");
        for pack in packs {
            assert!(pack.digest.starts_with("sha256:"), "{pack:?}");
            assert_eq!(pack.digest.len(), "sha256:".len() + 64, "{pack:?}");
            assert_eq!(
                pack.rules.is_empty(),
                pack.id == "accessibility",
                "{pack:?}"
            );
            assert_eq!(
                pack.opt_in,
                pack.id == "storybook" || pack.id == "visual-check",
                "{pack:?}"
            );
        }
        assert!(!recommended().unwrap().contains(&"storybook".to_owned()));
        assert!(!recommended().unwrap().contains(&"visual-check".to_owned()));
    }
}
