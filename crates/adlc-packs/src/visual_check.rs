//! The opt-in `visual-check` rule pack (contract §11.2, "Visual-check pack").
//!
//! A repository turns it on in `packs.use` and sets its capture commands in
//! `packs.visual-check`. The core reads both from the config of the run base. The pack's
//! commands capture PNG files; the core only chooses the capture rung, compares the files and
//! stores them ([`adlc_evidence::visual`]). This module holds no browser or Storybook logic. The
//! story and component globs are settings of the pack, so it needs no other pack.
use crate::{PackError, manifest};
use adlc_evidence::visual::{Mask, Tolerance};
use adlc_paths::glob::{any_match, matches};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, sync::OnceLock};

/// The pack id in `packs.use`, and the key of its settings under `packs`.
pub const ID: &str = "visual-check";
/// The step of the pack's statements.
pub const STEP: &str = "visual-check";
/// The pack data. Its bytes are part of the pack digest.
pub(crate) const DATA: &[u8] = include_bytes!("../../adlc-review/rule-packs/visual-check.json");
/// The fewest and the most retakes of each side.
pub const RETAKES: std::ops::RangeInclusive<u8> = 2..=5;
/// The most preview pages.
pub const MAX_PAGES: usize = 32;

const KEYS: [&str; 8] = [
    "stories",
    "preview",
    "retakes",
    "tolerance",
    "masks",
    "storyGlobs",
    "componentGlobs",
    "componentExclude",
];
const SHAPE: &str = "Set packs.visual-check to {\"stories\": \"<command>\", \"preview\": {\"command\": \"<command>\", \"url\": \"<https url>\", \"pages\": [\"/path\"]}, \"retakes\": 3, \"tolerance\": {\"pixels\": 0, \"channel\": 0}, \"masks\": [{\"shot\": \"<glob>\", \"x\": 0, \"y\": 0, \"width\": 1, \"height\": 1}], \"storyGlobs\": [globs], \"componentGlobs\": [globs], \"componentExclude\": [globs]}. Every key is optional. Then repeat the request.";

/// The shipped defaults of the pack data.
#[derive(Debug)]
pub(crate) struct Defaults {
    pub(crate) rules: BTreeSet<String>,
    retakes: u8,
    tolerance: Tolerance,
    story_globs: Vec<String>,
    component_globs: Vec<String>,
    component_exclude: Vec<String>,
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

fn asset_error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Restore the built-in pack assets or reinstall the core, then repeat the request.",
    )
}

/// The pack data, read once.
pub(crate) fn defaults() -> Result<&'static Defaults, PackError> {
    static DEFAULTS: OnceLock<Result<Defaults, PackError>> = OnceLock::new();
    DEFAULTS
        .get_or_init(|| {
            let bad = |what: &str| asset_error(format!("Pack `{ID}` data has no valid `{what}`."));
            let data: Value = serde_json::from_slice(DATA)
                .map_err(|e| asset_error(format!("Pack `{ID}` has invalid data: {e}.")))?;
            let rules = data["rules"]
                .as_array()
                .and_then(|list| {
                    list.iter()
                        .map(|rule| rule.as_str().map(str::to_owned))
                        .collect::<Option<BTreeSet<_>>>()
                })
                .ok_or_else(|| bad("rules"))?;
            let retakes = data["retakes"]
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| RETAKES.contains(n))
                .ok_or_else(|| bad("retakes"))?;
            let tolerance =
                serde_json::from_value(data["tolerance"].clone()).map_err(|_| bad("tolerance"))?;
            let list = |key: &str| strings(&data[key]).ok_or_else(|| bad(key));
            Ok(Defaults {
                rules,
                retakes,
                tolerance,
                story_globs: list("storyGlobs")?,
                component_globs: list("componentGlobs")?,
                component_exclude: list("componentExclude")?,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The `preview` rung: a command that captures pages of a running preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub command: String,
    /// The preview address that the command opens, when the repository has a fixed one.
    pub url: Option<String>,
    /// The page paths to capture, each starting with `/`.
    pub pages: Vec<String>,
}

/// A mask of the shots whose names match `shot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShotMask {
    pub shot: String,
    pub mask: Mask,
}

/// The repository settings of the pack: `packs.visual-check` of the run base's config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The command that captures Storybook stories.
    pub stories: Option<String>,
    pub preview: Option<Preview>,
    /// Captures of each side, to tell a stable difference from a flaky one.
    pub retakes: u8,
    pub tolerance: Tolerance,
    pub masks: Vec<ShotMask>,
    /// Globs of the story files.
    pub story_globs: Vec<String>,
    /// Globs of the component files that may have a story.
    pub component_globs: Vec<String>,
    /// Globs of files that `component_globs` matches but that are no component.
    pub component_exclude: Vec<String>,
}

fn config_error(message: impl Into<String>) -> PackError {
    PackError::new(format!(".adlc/config.json: {}", message.into()), SHAPE)
}

fn command(value: &Value, key: &str) -> Result<String, PackError> {
    let text = value.as_str().map(str::trim).unwrap_or_default();
    if text.is_empty()
        || text.contains(['\n', '\r', '\0'])
        || crate::command::words(text).is_empty()
    {
        return Err(config_error(format!(
            "packs.visual-check.{key} must be one command on one line."
        )));
    }
    Ok(text.to_owned())
}

fn object<'a>(
    value: &'a Value,
    key: &str,
    keys: &[&str],
) -> Result<&'a serde_json::Map<String, Value>, PackError> {
    let fields = value
        .as_object()
        .ok_or_else(|| config_error(format!("packs.{key} must be an object.")))?;
    if let Some(unknown) = fields.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(config_error(format!(
            "Unknown key `packs.{key}.{unknown}`."
        )));
    }
    Ok(fields)
}

fn number(value: Option<&Value>, key: &str, max: u64) -> Result<Option<u64>, PackError> {
    value
        .map(|value| {
            value.as_u64().filter(|n| *n <= max).ok_or_else(|| {
                config_error(format!(
                    "packs.visual-check.{key} must be a whole number from 0 to {max}."
                ))
            })
        })
        .transpose()
}

fn preview(value: &Value) -> Result<Preview, PackError> {
    let fields = object(value, "visual-check.preview", &["command", "url", "pages"])?;
    let command = command(
        fields
            .get("command")
            .ok_or_else(|| config_error("packs.visual-check.preview needs a `command`."))?,
        "preview.command",
    )?;
    let url = fields
        .get("url")
        .map(|url| {
            url.as_str()
                .filter(|url| {
                    (url.starts_with("https://") || url.starts_with("http://"))
                        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
                })
                .map(str::to_owned)
                .ok_or_else(|| {
                    config_error(
                        "packs.visual-check.preview.url must be an http or https address without spaces.",
                    )
                })
        })
        .transpose()?;
    let pages: Vec<String> = match fields.get("pages") {
        None => vec!["/".into()],
        Some(list) => list
            .as_array()
            .filter(|list| (1..=MAX_PAGES).contains(&list.len()))
            .and_then(|list| {
                list.iter()
                    .map(|page| {
                        page.as_str()
                            .filter(|page| {
                                page.starts_with('/')
                                    && !page.starts_with("//")
                                    && !page.chars().any(|c| c.is_whitespace() || c.is_control())
                            })
                            .map(str::to_owned)
                    })
                    .collect()
            })
            .ok_or_else(|| {
                config_error(format!(
                    "packs.visual-check.preview.pages must be a list of 1 to {MAX_PAGES} paths that start with one `/`."
                ))
            })?,
    };
    if pages.iter().collect::<BTreeSet<_>>().len() != pages.len() {
        return Err(config_error(
            "packs.visual-check.preview.pages names a page more than once.",
        ));
    }
    Ok(Preview {
        command,
        url,
        pages,
    })
}

fn mask(value: &Value) -> Result<ShotMask, PackError> {
    let fields = object(
        value,
        "visual-check.masks[]",
        &["shot", "x", "y", "width", "height"],
    )?;
    let shot = fields
        .get("shot")
        .and_then(Value::as_str)
        .filter(|glob| !glob.is_empty() && !glob.contains(['/', '\\']) && glob.len() <= 64)
        .ok_or_else(|| {
            config_error("Each packs.visual-check.masks entry needs `shot`, a glob of shot names.")
        })?
        .to_owned();
    let side = |key: &str| -> Result<u32, PackError> {
        fields
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| {
                config_error(format!(
                    "Each packs.visual-check.masks entry needs `{key}`, a whole number of pixels."
                ))
            })
    };
    let mask = Mask {
        x: side("x")?,
        y: side("y")?,
        width: side("width")?,
        height: side("height")?,
    };
    if mask.width == 0 || mask.height == 0 {
        return Err(config_error(
            "A packs.visual-check.masks entry has a zero width or height.",
        ));
    }
    Ok(ShotMask { shot, mask })
}

fn globs(
    fields: &serde_json::Map<String, Value>,
    key: &str,
    default: &[String],
) -> Result<Vec<String>, PackError> {
    let Some(value) = fields.get(key) else {
        return Ok(default.to_vec());
    };
    let list = strings(value)
        .filter(|list| !list.is_empty() || key == "componentExclude")
        .ok_or_else(|| {
            config_error(format!(
                "packs.visual-check.{key} must be a nonempty list of globs."
            ))
        })?;
    for glob in &list {
        adlc_paths::config::relative_pattern(glob).map_err(|_| {
            config_error(format!(
                "packs.visual-check.{key} has `{glob}`, which is not a relative path glob. Write each glob relative to the repository root with `/` separators"
            ))
        })?;
    }
    Ok(list)
}

/// Read and check `packs.visual-check`.
pub(crate) fn parse(value: &Value) -> Result<Settings, PackError> {
    let fields = object(value, ID, &KEYS)?;
    let defaults = defaults()?;
    let stories = fields
        .get("stories")
        .map(|value| command(value, "stories"))
        .transpose()?;
    let retakes = match number(fields.get("retakes"), "retakes", u64::from(*RETAKES.end()))? {
        None => defaults.retakes,
        Some(n) => u8::try_from(n)
            .ok()
            .filter(|n| RETAKES.contains(n))
            .ok_or_else(|| {
                config_error(format!(
                    "packs.visual-check.retakes must be from {} to {}.",
                    RETAKES.start(),
                    RETAKES.end()
                ))
            })?,
    };
    let tolerance = match fields.get("tolerance") {
        None => defaults.tolerance,
        Some(value) => {
            let fields = object(value, "visual-check.tolerance", &["pixels", "channel"])?;
            Tolerance {
                pixels: number(
                    fields.get("pixels"),
                    "tolerance.pixels",
                    u64::from(u32::MAX),
                )?
                .unwrap_or(defaults.tolerance.pixels),
                channel: number(fields.get("channel"), "tolerance.channel", 255)?
                    .map_or(defaults.tolerance.channel, |n| n as u8),
            }
        }
    };
    let masks = match fields.get("masks") {
        None => vec![],
        Some(list) => list
            .as_array()
            .ok_or_else(|| config_error("packs.visual-check.masks must be a list."))?
            .iter()
            .map(mask)
            .collect::<Result<_, _>>()?,
    };
    Ok(Settings {
        stories,
        preview: fields.get("preview").map(preview).transpose()?,
        retakes,
        tolerance,
        masks,
        story_globs: globs(fields, "storyGlobs", &defaults.story_globs)?,
        component_globs: globs(fields, "componentGlobs", &defaults.component_globs)?,
        component_exclude: globs(fields, "componentExclude", &defaults.component_exclude)?,
    })
}

impl Settings {
    /// The settings as canonical JSON, with the defaults filled in. The pack digest covers it.
    pub fn to_json(&self) -> Value {
        // Keys in sorted order, so the bytes are the same with or without ordered maps.
        json!({
            "masks": self.masks.iter().map(|m| json!({
                "height": m.mask.height, "shot": m.shot, "width": m.mask.width,
                "x": m.mask.x, "y": m.mask.y,
            })).collect::<Vec<_>>(),
            "preview": self.preview.as_ref().map(|p| json!({
                "command": p.command, "pages": p.pages, "url": p.url,
            })),
            "retakes": self.retakes,
            "stories": self.stories,
            "storyGlobs": self.story_globs,
            "componentExclude": self.component_exclude,
            "componentGlobs": self.component_globs,
            "tolerance": {"channel": self.tolerance.channel, "pixels": self.tolerance.pixels},
        })
    }

    /// Whether `path` is a story file.
    pub fn is_story(&self, path: &str) -> bool {
        any_match(&self.story_globs, path)
    }

    /// Whether `path` is a component that may have a story: `componentGlobs` matches it, and it
    /// is not excluded, not a story and not a test file of a built-in language pack.
    pub fn is_component(&self, path: &str) -> bool {
        any_match(&self.component_globs, path)
            && !any_match(&self.component_exclude, path)
            && !self.is_story(path)
            && !manifest::builtin().is_ok_and(|packs| packs.iter().any(|pack| pack.is_test(path)))
    }

    /// The story of a component: a file in the same folder whose name is the component's name
    /// without its last extension, then `.stories.`, and that `storyGlobs` matches.
    pub fn story_for(&self, top: &Path, component: &str) -> Option<String> {
        let (folder, name) = match component.rsplit_once('/') {
            Some((folder, name)) => (Some(folder), name),
            None => (None, component),
        };
        let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
        let prefix = format!("{stem}.stories.");
        let dir = folder.map_or_else(|| top.to_path_buf(), |folder| top.join(folder));
        let mut found: Vec<String> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|file| file.starts_with(&prefix))
            .map(|file| folder.map_or_else(|| file.clone(), |folder| format!("{folder}/{file}")))
            .filter(|path| self.is_story(path))
            .collect();
        found.sort();
        found.into_iter().next()
    }

    /// The masks of the shot `name`, in config order.
    pub fn masks_for(&self, name: &str) -> Vec<Mask> {
        self.masks
            .iter()
            .filter(|m| matches(&m.shot, name))
            .map(|m| m.mask)
            .collect()
    }
}

/// The capture rung that the ladder chooses for a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rung {
    /// Capture the stories of the changed components. The targets are story files.
    Stories {
        command: String,
        targets: Vec<String>,
    },
    /// Capture the preview pages. The targets are page paths.
    Preview { preview: Preview },
    /// No rung applies. The core records `not-run` with this reason and asks no person.
    None { reason: String },
}

impl Rung {
    /// The rung name in the evidence record.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Stories { .. } => "stories",
            Self::Preview { .. } => "preview",
            Self::None { .. } => "none",
        }
    }
}

/// Choose the capture rung for the changed `paths` of the working tree at `top`.
///
/// 1. `stories`, when the pack sets `stories` and a changed path is a component with a story
///    or a story file.
/// 2. Otherwise `preview`, when the pack sets `preview`.
/// 3. Otherwise none, with the reason.
pub fn rung(top: &Path, settings: &Settings, paths: &[String]) -> Rung {
    let targets: Vec<String> = match &settings.stories {
        Some(_) => paths
            .iter()
            .filter_map(|path| {
                if settings.is_story(path) {
                    top.join(path).is_file().then(|| path.clone())
                } else if settings.is_component(path) && top.join(path).is_file() {
                    settings.story_for(top, path)
                } else {
                    None
                }
            })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
        None => vec![],
    };
    match (&settings.stories, &settings.preview) {
        (Some(command), _) if !targets.is_empty() => Rung::Stories {
            command: command.clone(),
            targets,
        },
        (_, Some(preview)) => Rung::Preview {
            preview: preview.clone(),
        },
        (Some(_), None) => Rung::None {
            reason: "The change has no component with a story and no story file, and packs.visual-check sets no preview.".into(),
        },
        (None, None) => Rung::None {
            reason: "packs.visual-check sets no capture command: no stories command and no preview.".into(),
        },
    }
}

/// The pack settings of the run base's config at `base`, or `None` when the base does not turn
/// the pack on. The working tree never changes them.
pub fn at_base(top: &Path, base: &str) -> Result<Option<Settings>, PackError> {
    let text = crate::team_rules::base_text(top, base, ".adlc/config.json").map_err(|message| {
        PackError::new(
            message,
            "Check that the run base commit is in the repository, then call done again.",
        )
    })?;
    let Some(text) = text else {
        return Ok(None);
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    if value.get("packs").is_none() {
        return Ok(None);
    }
    Ok(crate::rule_packs::choice(Some(&text))?.visual_check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_fill_every_key() {
        let parsed = parse(&json!({})).unwrap();
        assert_eq!(parsed.retakes, 3);
        assert_eq!(parsed.tolerance, Tolerance::default());
        assert_eq!(parsed.stories, None);
        assert_eq!(parsed.preview, None);
        let preview = parse(&json!({"preview": {"command": "npm run shots"}})).unwrap();
        assert_eq!(preview.preview.unwrap().pages, vec!["/".to_owned()]);
    }

    #[test]
    fn masks_match_shot_names_by_glob() {
        let parsed = parse(&json!({"masks": [
            {"shot": "button-*", "x": 0, "y": 0, "width": 4, "height": 4},
            {"shot": "*", "x": 1, "y": 1, "width": 1, "height": 1}
        ]}))
        .unwrap();
        assert_eq!(parsed.masks_for("button-primary").len(), 2);
        assert_eq!(parsed.masks_for("home").len(), 1);
    }

    #[test]
    fn a_wrong_shape_refuses_with_the_fix() {
        for (value, needle) in [
            (json!([]), "must be an object"),
            (json!({"snap": 1}), "Unknown key `packs.visual-check.snap`"),
            (json!({"stories": " "}), "stories must be one command"),
            (json!({"retakes": 1}), "retakes must be from 2 to 5"),
            (
                json!({"storyGlobs": []}),
                "storyGlobs must be a nonempty list",
            ),
            (
                json!({"componentGlobs": ["../x/*.tsx"]}),
                "not a relative path glob",
            ),
            (json!({"componentExclude": [3]}), "componentExclude must be"),
            (json!({"retakes": 9}), "retakes must be a whole number"),
            (
                json!({"tolerance": {"channel": 256}}),
                "channel must be a whole number",
            ),
            (
                json!({"tolerance": {"ratio": 1}}),
                "Unknown key `packs.visual-check.tolerance.ratio`",
            ),
            (json!({"preview": {}}), "needs a `command`"),
            (
                json!({"preview": {"command": "x", "pages": []}}),
                "pages must be a list",
            ),
            (
                json!({"preview": {"command": "x", "pages": ["home"]}}),
                "pages must be a list",
            ),
            (
                json!({"preview": {"command": "x", "pages": ["/", "/"]}}),
                "more than once",
            ),
            (
                json!({"preview": {"command": "x", "url": "file:///tmp"}}),
                "http or https",
            ),
            (
                json!({"masks": [{"shot": "a", "x": 0, "y": 0, "width": 0, "height": 1}]}),
                "zero width",
            ),
            (
                json!({"masks": [{"shot": "a/b", "x": 0, "y": 0, "width": 1, "height": 1}]}),
                "needs `shot`",
            ),
            (
                json!({"masks": [{"shot": "a", "x": -1, "y": 0, "width": 1, "height": 1}]}),
                "needs `x`",
            ),
        ] {
            let error = parse(&value).unwrap_err();
            assert!(error.message.contains(needle), "{value}: {error}");
        }
    }
}
