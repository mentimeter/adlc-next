//! Rule packs that a repository chooses in `.adlc/config.json` `packs` (§11.2).
//!
//! The core reads the choice from the config of the run base, so a change cannot switch off
//! the checks that judge it. A config without `packs` gets the recommended set. An opt-in pack,
//! such as `storybook` or `visual-check`, is never in the recommended set.
use crate::{PackError, manifest, storybook, visual_check};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, collections::BTreeSet, path::Path, sync::OnceLock};

/// The schema of the certificate evidence for one active pack.
pub const PACK_EVIDENCE_SCHEMA: &str = "adlc.rule-pack/1";
/// The name prefix of that certificate evidence.
pub const PACK_EVIDENCE_PREFIX: &str = adlc_evidence::RULE_PACK_PREFIX;
/// The schema of the certificate evidence for one rule that `packs.off` turns off.
pub const RULE_OFF_SCHEMA: &str = "adlc.rule-off/1";
/// The name prefix of that certificate evidence. The rule follows it.
pub const RULE_OFF_PREFIX: &str = adlc_evidence::RULE_OFF_PREFIX;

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

impl Choice {
    /// The packs whose specialties the run matches: each external pack, then each active
    /// built-in specialty pack, by id (§11.2, "Specialties").
    pub fn specialty_packs(&self) -> Vec<crate::external::External> {
        let mut packs = self.external.clone();
        packs.extend(
            self.packs
                .iter()
                .filter_map(|pack| crate::specialty::builtin(&pack.id)),
        );
        packs.sort_by(|a, b| a.config.id.cmp(&b.config.id));
        packs
    }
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
/// - `design`: the opt-in specialty for UI work from a design (§11.2, "Specialties").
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
            let design = crate::specialty::builtin_files(crate::specialty::DESIGN_ID)
                .expect("built-in design pack");
            packs.push(RulePack {
                id: crate::specialty::DESIGN_ID.into(),
                digest: crate::external::digest(&design),
                rules: BTreeSet::new(),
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

/// The ids of the floor rules: the engine rules and the common rules of adlc-lint. They run
/// in every repository, so `packs.off` can never name one. They cover secrets, blanket disable
/// comments and ignores without a reason.
pub fn floor_rules() -> Result<&'static BTreeSet<String>, PackError> {
    static FLOOR: OnceLock<Result<BTreeSet<String>, PackError>> = OnceLock::new();
    FLOOR
        .get_or_init(|| {
            let mut ids: BTreeSet<String> = adlc_lint::ENGINE_IDS
                .iter()
                .map(|id| (*id).to_owned())
                .collect();
            let data: Value = serde_json::from_str(adlc_lint::COMMON_RULES)
                .map_err(|e| asset_error(format!("The common lint rules are invalid: {e}.")))?;
            for rule in data["rules"].as_array().into_iter().flatten() {
                let id = rule["id"]
                    .as_str()
                    .ok_or_else(|| asset_error("A common lint rule has no id.".into()))?;
                ids.insert(id.to_owned());
            }
            Ok(ids)
        })
        .as_ref()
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
        let named = rule.rsplit_once('/').map_or(rule, |(_, id)| id);
        if floor_rules()?.contains(named) {
            return Err(config_error(
                format!(
                    "packs.off names `{named}`, a floor rule. Floor rules protect the core's own guarantees and are never turned off."
                ),
                format!(
                    "Remove `{rule}` from packs.off. To keep one finding of `{named}`, use an adlc-lint ignore with a reason, then repeat the request."
                ),
            ));
        }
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
/// A pack left out of `packs.use` does not run, and a rule in `packs.off` does not run. The
/// rules of the opt-in `storybook` and `visual-check` packs are checks, not lint data. This
/// version cannot turn one of them off, so it refuses that, and a run never claims fewer checks
/// than it ran.
pub fn choice(config: Option<&str>) -> Result<Choice, PackError> {
    let choice = parse(config)?;
    if let Some(entry) = choice.off.iter().find(|entry| {
        let pack = entry.rule.split_once('/').map_or("", |(pack, _)| pack);
        pack == storybook::ID || pack == visual_check::ID
    }) {
        let pack = entry.rule.split_once('/').map_or("", |(pack, _)| pack);
        return Err(config_error(
            format!(
                "packs.off turns off `{}`. This version cannot turn off one rule of the opt-in `{pack}` pack yet.",
                entry.rule
            ),
            format!(
                "Remove `{}` from packs.off. To skip the whole pack, remove `{pack}` from packs.use. Then repeat the request.",
                entry.rule
            ),
        ));
    }
    Ok(choice)
}

/// The pack locks of an organisation policy file (§12, "Rule pack locks and nested configs").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// The policy file, from the repository root, as `.adlc/config.json` names it.
    pub file: String,
    /// The built-in packs that the organisation locks on, sorted by id.
    pub locks: BTreeSet<String>,
}

/// The most nested `.adlc/config.json` files that the core reads in one run base.
pub const MAX_NESTED: usize = 32;

fn policy_error(file: &str, message: impl Into<String>) -> PackError {
    PackError::new(
        format!("{file}: {}", message.into()),
        format!(
            "Set packs in the organisation policy {file} to {{\"lock\": [built-in pack ids]}}, or remove it, then repeat the request."
        ),
    )
}

/// Read the `packs` section of an organisation policy file.
///
/// The section holds only `lock`: a list of built-in pack ids, each once. Every other shape
/// refuses, so an unknown or invalid lock never reads as no lock.
pub fn policy(file: &str, text: &str) -> Result<Policy, PackError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| policy_error(file, format!("Invalid JSON: {e}.")))?;
    let object = value
        .as_object()
        .ok_or_else(|| policy_error(file, "Expected an object."))?;
    let mut locks = BTreeSet::new();
    let Some(packs) = object.get("packs") else {
        return Ok(Policy {
            file: file.into(),
            locks,
        });
    };
    let packs = packs
        .as_object()
        .ok_or_else(|| policy_error(file, "packs must be an object."))?;
    if let Some(key) = packs.keys().find(|key| key.as_str() != "lock") {
        return Err(policy_error(
            file,
            format!("Unknown key `packs.{key}`. The policy can only lock packs on."),
        ));
    }
    let Some(list) = packs.get("lock") else {
        return Err(policy_error(file, "packs needs a `lock` list."));
    };
    let list = list
        .as_array()
        .ok_or_else(|| policy_error(file, "packs.lock must be a list of pack ids."))?;
    let builtin = builtin()?;
    for id in list {
        let id = id
            .as_str()
            .ok_or_else(|| policy_error(file, "packs.lock must be a list of pack ids."))?;
        if !builtin.iter().any(|pack| pack.id == id) {
            let known = builtin
                .iter()
                .map(|pack| pack.id.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(PackError::new(
                format!("{file}: Unknown pack `{id}` in packs.lock."),
                format!(
                    "Lock only built-in packs ({known}) in the organisation policy {file}, then repeat the request."
                ),
            ));
        }
        if !locks.insert(id.to_owned()) {
            return Err(policy_error(
                file,
                format!("Pack `{id}` is in packs.lock more than once."),
            ));
        }
    }
    Ok(Policy {
        file: file.into(),
        locks,
    })
}

/// The file of a nested config in `dir`.
fn nested_file(dir: &str) -> String {
    format!("{dir}/.adlc/config.json")
}

/// Read a nested `<dir>/.adlc/config.json`. It may only add external packs for the files
/// under `dir`. Their folder and globs are relative to `dir`, and come back from the
/// repository root.
pub fn nested(dir: &str, text: &str) -> Result<Vec<crate::external::ExternalRef>, PackError> {
    let file = nested_file(dir);
    let shape = format!(
        "Set {file} to {{\"packs\": {{\"external\": [...]}}}} to add packs under {dir}/, or remove it, then repeat the request."
    );
    let error = |message: String| PackError::new(format!("{file}: {message}"), shape.clone());
    if !crate::external::path_valid(dir) {
        return Err(error(
            "The folder is not a plain path inside the repository.".into(),
        ));
    }
    let value: Value =
        serde_json::from_str(text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
    let object = value
        .as_object()
        .ok_or_else(|| error("Expected an object.".into()))?;
    if let Some(key) = object.keys().find(|key| key.as_str() != "packs") {
        return Err(error(format!(
            "Unknown key `{key}`. A nested config holds only packs."
        )));
    }
    let Some(packs) = object.get("packs") else {
        return Ok(vec![]);
    };
    let packs = packs
        .as_object()
        .ok_or_else(|| error("packs must be an object.".into()))?;
    for key in packs.keys() {
        match key.as_str() {
            "external" => {}
            "use" | "off" => {
                return Err(PackError::new(
                    format!(
                        "{file}: packs.{key} would choose or turn off packs under {dir}/. A nested config can only add packs."
                    ),
                    format!(
                        "Remove packs.{key} from {file}. Turn a pack or a rule off only in the root .adlc/config.json or the organisation policy, then repeat the request."
                    ),
                ));
            }
            _ => {
                return Err(error(format!(
                    "Unknown key `packs.{key}`. A nested config can only add packs.external."
                )));
            }
        }
    }
    let Some(entries) = packs.get("external") else {
        return Ok(vec![]);
    };
    let ids: Vec<&str> = builtin()?.iter().map(|pack| pack.id.as_str()).collect();
    let refs = crate::external::parse_refs(entries, &ids).map_err(|e| {
        PackError::new(
            e.message.replacen(".adlc/config.json", &file, 1),
            e.next.replacen(".adlc/config.json", &file, 1),
        )
    })?;
    Ok(refs
        .into_iter()
        .map(|mut pack| {
            pack.path = format!("{dir}/{}", pack.path);
            for pattern in &mut pack.paths {
                *pattern = format!("{dir}/{pattern}");
            }
            pack
        })
        .collect())
}

/// Read the `packs` choice of a run base: the root config, the organisation policy that it
/// names and the nested configs, as `(folder, text)` pairs (§12, "Rule pack locks and
/// nested configs").
///
/// - Every pack that the policy locks must be active, with no rule in `packs.off`, or the
///   choice refuses and names the policy file. The repository and nested configs have no key
///   that lifts a lock.
/// - A nested config only adds external packs, for the files under its folder.
pub fn choice_with(
    config: Option<&str>,
    policy: Option<&Policy>,
    nested_configs: &[(String, String)],
) -> Result<Choice, PackError> {
    let shape = parse(config)?;
    if let Some(policy) = policy {
        for id in &policy.locks {
            if !shape.packs.iter().any(|pack| &pack.id == id) {
                return Err(PackError::new(
                    format!(
                        "Pack `{id}` is locked on by the organisation policy {}, and .adlc/config.json leaves it out.",
                        policy.file
                    ),
                    format!(
                        "Add `{id}` to packs.use in .adlc/config.json, or ask the policy owner to remove it from packs.lock in {}, then repeat the request.",
                        policy.file
                    ),
                ));
            }
            if let Some(entry) = shape
                .off
                .iter()
                .find(|entry| entry.rule.split_once('/').map(|(pack, _)| pack) == Some(id))
            {
                return Err(PackError::new(
                    format!(
                        "Pack `{id}` is locked on by the organisation policy {}, and packs.off in .adlc/config.json turns off its rule `{}`.",
                        policy.file, entry.rule
                    ),
                    format!(
                        "Remove `{}` from packs.off in .adlc/config.json, or ask the policy owner to remove `{id}` from packs.lock in {}, then repeat the request.",
                        entry.rule, policy.file
                    ),
                ));
            }
        }
    }
    let mut choice = choice(config)?;
    if nested_configs.len() > MAX_NESTED {
        return Err(PackError::new(
            format!(
                "The run base holds {} nested .adlc/config.json files, more than the limit of {MAX_NESTED}.",
                nested_configs.len()
            ),
            "Merge the nested configs into fewer folders, then repeat the request.",
        ));
    }
    let mut sources: Vec<(String, String)> = choice
        .external
        .iter()
        .map(|pack| (pack.config.id.clone(), ".adlc/config.json".to_owned()))
        .collect();
    for (dir, text) in nested_configs {
        for config in nested(dir, text)? {
            let file = nested_file(dir);
            if let Some((_, first)) = sources.iter().find(|(id, _)| *id == config.id) {
                return Err(PackError::new(
                    format!(
                        "External pack id `{}` is in packs.external of both {first} and {file}.",
                        config.id
                    ),
                    "Give each external pack its own id, then repeat the request.",
                ));
            }
            sources.push((config.id.clone(), file));
            choice.external.push(crate::external::External {
                config,
                state: crate::external::Loaded::Unread,
            });
        }
    }
    choice
        .external
        .sort_by(|a, b| a.config.id.cmp(&b.config.id));
    Ok(choice)
}

/// The `packs` choice of the run base's root config at `base`, with the pack locks of the
/// organisation policy that it names. The working tree never changes it.
///
/// The start of a run checks the whole choice, nested configs and policy paths included. This
/// reader gives the static checks the built-in packs and the rules turned off.
pub fn at_base(top: &Path, base: &str) -> Result<Choice, PackError> {
    let read = |path: &str| {
        crate::team_rules::base_text(top, base, path).map_err(|message| {
            PackError::new(
                message,
                "Check that the run base commit is in the repository, then call done again.",
            )
        })
    };
    let text = read(".adlc/config.json")?;
    let named = text
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|value| {
            value
                .get("policy")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .filter(|path| crate::external::path_valid(path));
    let policy = match named {
        None => None,
        Some(file) => match read(&file)? {
            None => None,
            Some(policy_text) => Some(policy(&file, &policy_text)?),
        },
    };
    choice_with(text.as_deref(), policy.as_ref(), &[])
}

impl Choice {
    /// Whether the built-in pack `id` is active in this choice.
    pub fn is_active(&self, id: &str) -> bool {
        self.packs.iter().any(|pack| pack.id == id)
    }

    /// The rules of the built-in pack `id` that `packs.off` turns off, without the pack prefix.
    pub fn off_rules(&self, id: &str) -> BTreeSet<&str> {
        self.off
            .iter()
            .filter_map(|entry| entry.rule.split_once('/'))
            .filter(|(pack, _)| *pack == id)
            .map(|(_, rule)| rule)
            .collect()
    }

    /// The lint data `text` of the built-in rule pack `id` as this choice runs it.
    ///
    /// - `None` when the pack is not active, so none of its rules run.
    /// - The text without the rules that `packs.off` turns off.
    /// - The same bytes when no rule of the pack is off.
    pub fn lint_text<'a>(
        &self,
        id: &str,
        text: &'a str,
    ) -> Result<Option<Cow<'a, str>>, PackError> {
        if !self.is_active(id) {
            return Ok(None);
        }
        let off = self.off_rules(id);
        if off.is_empty() {
            return Ok(Some(Cow::Borrowed(text)));
        }
        let mut data: Value = serde_json::from_str(text)
            .map_err(|e| asset_error(format!("Pack `{id}` has invalid lint data: {e}.")))?;
        let rules = data
            .get_mut("rules")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| asset_error(format!("Pack `{id}` has no lint rule list.")))?;
        rules.retain(|rule| !rule["id"].as_str().is_some_and(|rule| off.contains(rule)));
        Ok(Some(Cow::Owned(data.to_string())))
    }

    /// The certificate evidence: one `(name, JSON)` pair for each built-in pack and each
    /// external pack, by id, and one for each rule that `packs.off` turns off. A refused
    /// external pack has an entry that names the reason.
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
        records.extend(self.off.iter().map(|entry| {
            (
                format!("{RULE_OFF_PREFIX}{}", entry.rule),
                json!({
                    "schema": RULE_OFF_SCHEMA,
                    "rule": entry.rule,
                    "reason": entry.reason,
                }),
            )
        }));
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
        // and the opt-in design, storybook and visual-check packs.
        let mut expected = vec![
            "accessibility".to_owned(),
            "design".to_owned(),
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
                pack.id == "accessibility" || pack.id == "design",
                "{pack:?}"
            );
            assert_eq!(
                pack.opt_in,
                pack.id == "design" || pack.id == "storybook" || pack.id == "visual-check",
                "{pack:?}"
            );
        }
        assert!(!recommended().unwrap().contains(&"storybook".to_owned()));
        assert!(!recommended().unwrap().contains(&"visual-check".to_owned()));
    }
}
