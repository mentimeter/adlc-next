//! The opt-in `storybook` rule pack (contract §11.2, "Storybook pack").
//!
//! A repository turns it on in `packs.use` and sets its commands in `packs.storybook`. The core
//! reads both from the config of the run base, so a change cannot edit the checks that judge it.
//! At `static-checks` the pack refuses a changed component without a story, and runs the
//! repository's story build and, when set, its story tests.
use crate::{PackError, manifest};
use adlc_paths::glob::any_match;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, sync::OnceLock};

/// The pack id in `packs.use`, and the key of its settings under `packs`.
pub const ID: &str = "storybook";
/// The pack data. Its bytes are part of the pack digest.
pub(crate) const DATA: &[u8] = include_bytes!("../../adlc-review/rule-packs/storybook.json");

const KEYS: [&str; 5] = ["build", "test", "components", "exclude", "stories"];
const SHAPE: &str = "Set packs.storybook to {\"build\": \"<command>\", \"test\": \"<command>\", \"components\": [globs], \"exclude\": [globs], \"stories\": [globs]}. Only build is required. Then repeat the request.";

/// The shipped defaults of the pack data.
#[derive(Debug)]
pub(crate) struct Defaults {
    pub(crate) rules: BTreeSet<String>,
    components: Vec<String>,
    exclude: Vec<String>,
    stories: Vec<String>,
}

fn asset_error(message: impl Into<String>) -> PackError {
    PackError::new(
        message,
        "Restore the built-in pack assets or reinstall the core, then repeat the request.",
    )
}

fn strings(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
}

/// The pack data, read once.
pub(crate) fn defaults() -> Result<&'static Defaults, PackError> {
    static DEFAULTS: OnceLock<Result<Defaults, PackError>> = OnceLock::new();
    DEFAULTS
        .get_or_init(|| {
            let data: Value = serde_json::from_slice(DATA)
                .map_err(|e| asset_error(format!("Pack `{ID}` has invalid data: {e}.")))?;
            let list = |key: &str| {
                strings(&data[key])
                    .ok_or_else(|| asset_error(format!("Pack `{ID}` data has no `{key}` list.")))
            };
            Ok(Defaults {
                rules: list("rules")?.into_iter().collect(),
                components: list("components")?,
                exclude: list("exclude").unwrap_or_default(),
                stories: list("stories")?,
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The repository settings of the pack: `packs.storybook` of the run base's config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The command that builds every story. It fails when a story does not build.
    pub build: String,
    /// The command that runs the story tests, when the repository has them.
    pub test: Option<String>,
    /// Globs of the component files that need a story.
    pub components: Vec<String>,
    /// Globs of files that `components` matches but that need no story.
    pub exclude: Vec<String>,
    /// Globs of the story files.
    pub stories: Vec<String>,
}

fn config_error(message: impl Into<String>, next: impl Into<String>) -> PackError {
    PackError::new(format!(".adlc/config.json: {}", message.into()), next)
}

fn command(
    fields: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>, PackError> {
    let Some(value) = fields.get(key) else {
        return Ok(None);
    };
    let text = value.as_str().map(str::trim).unwrap_or_default();
    if text.is_empty()
        || text.contains(['\n', '\r', '\0'])
        || crate::command::words(text).is_empty()
    {
        return Err(config_error(
            format!("packs.storybook.{key} must be one command on one line."),
            SHAPE,
        ));
    }
    Ok(Some(text.to_owned()))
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
        .filter(|list| !list.is_empty() || key == "exclude")
        .ok_or_else(|| {
            config_error(
                format!("packs.storybook.{key} must be a nonempty list of globs."),
                SHAPE,
            )
        })?;
    for glob in &list {
        adlc_paths::config::relative_pattern(glob).map_err(|_| {
            config_error(
                format!("packs.storybook.{key} has `{glob}`, which is not a relative path glob."),
                "Write each glob relative to the repository root with `/` separators, such as `src/components/**/*.tsx`, then repeat the request.",
            )
        })?;
    }
    Ok(list)
}

/// Read and check `packs.storybook`.
pub(crate) fn parse(value: &Value) -> Result<Settings, PackError> {
    let fields = value
        .as_object()
        .ok_or_else(|| config_error("packs.storybook must be an object.", SHAPE))?;
    if let Some(key) = fields.keys().find(|key| !KEYS.contains(&key.as_str())) {
        return Err(config_error(
            format!("Unknown key `packs.storybook.{key}`."),
            SHAPE,
        ));
    }
    let defaults = defaults()?;
    let build = command(fields, "build")?.ok_or_else(|| {
        config_error(
            "packs.storybook needs a `build` command.",
            "Set packs.storybook.build to the command that builds your stories, such as `npm run build-storybook`, then repeat the request.",
        )
    })?;
    Ok(Settings {
        build,
        test: command(fields, "test")?,
        components: globs(fields, "components", &defaults.components)?,
        exclude: globs(fields, "exclude", &defaults.exclude)?,
        stories: globs(fields, "stories", &defaults.stories)?,
    })
}

impl Settings {
    /// The settings as canonical JSON, with the defaults filled in. The pack digest covers it.
    pub fn to_json(&self) -> Value {
        // Keys in sorted order, so the bytes are the same with or without ordered maps.
        json!({
            "build": self.build,
            "components": self.components,
            "exclude": self.exclude,
            "stories": self.stories,
            "test": self.test,
        })
    }

    /// Whether `path` is a story file.
    pub fn is_story(&self, path: &str) -> bool {
        any_match(&self.stories, path)
    }

    /// Whether `path` is a component that needs a story: `components` matches it, and it is
    /// not excluded, not a story and not a test file of a built-in language pack.
    pub fn is_component(&self, path: &str) -> bool {
        any_match(&self.components, path)
            && !any_match(&self.exclude, path)
            && !self.is_story(path)
            && !manifest::builtin().is_ok_and(|packs| packs.iter().any(|pack| pack.is_test(path)))
    }

    /// The story of a component: a file in the same folder whose name is the component's name
    /// without its last extension, then `.stories.`, and that `stories` matches.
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

    /// Whether a change to `path` can change what the stories build.
    pub fn touches(&self, path: &str) -> bool {
        any_match(&self.components, path) || self.is_story(path) || path.starts_with(".storybook/")
    }
}

/// One check of the pack at `static-checks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// `storybook/<rule>`.
    pub key: String,
    pub command: String,
}

/// What the pack does at `static-checks` for a set of changed paths.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The commands to run, in order: the build, then the tests.
    pub checks: Vec<Check>,
    /// Each changed component that still exists and has no story, by path.
    pub missing: Vec<String>,
}

impl Plan {
    /// The refusal text for missing stories, or `None` when every changed component has one.
    pub fn missing_message(&self, settings: &Settings) -> Option<String> {
        if self.missing.is_empty() {
            return None;
        }
        let mut lines = vec![format!(
            "Static check `{ID}/missing-story`: {} changed component(s) have no story.",
            self.missing.len()
        )];
        for path in &self.missing {
            let (stem, ext) = path.rsplit_once('.').unwrap_or((path, "tsx"));
            lines.push(format!(
                "- {path}: add a story in the same folder, such as `{stem}.stories.{ext}`."
            ));
        }
        lines.push(format!(
            "A story is a file next to the component whose name starts with the component's name and `.stories.`, and that packs.storybook.stories matches ({}).",
            settings.stories.join(", ")
        ));
        Some(lines.join("\n"))
    }
}

/// Plan the pack's checks for the changed `paths` of the working tree at `top`.
///
/// The story build and the story tests run only when a changed path is a component, a story
/// or under `.storybook/`, so a change that touches no story pays nothing.
pub fn plan(top: &Path, settings: &Settings, paths: &[String]) -> Plan {
    let missing = paths
        .iter()
        .filter(|path| settings.is_component(path) && top.join(path).is_file())
        .filter(|path| settings.story_for(top, path).is_none())
        .cloned()
        .collect();
    let mut checks = Vec::new();
    if paths.iter().any(|path| settings.touches(path)) {
        checks.push(Check {
            key: format!("{ID}/build"),
            command: settings.build.clone(),
        });
        if let Some(test) = &settings.test {
            checks.push(Check {
                key: format!("{ID}/test"),
                command: test.clone(),
            });
        }
    }
    Plan { checks, missing }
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
    // Other checks refuse a config that is not JSON; only a `packs` key can turn the pack on.
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    if value.get("packs").is_none() {
        return Ok(None);
    }
    Ok(crate::rule_packs::choice(Some(&text))?.storybook)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(value: Value) -> Result<Settings, PackError> {
        parse(&value)
    }

    #[test]
    fn defaults_fill_the_globs_and_build_is_required() {
        let parsed = settings(json!({"build": "npm run build-storybook"})).unwrap();
        assert_eq!(parsed.test, None);
        assert!(parsed.is_component("src/components/Button.tsx"));
        assert!(!parsed.is_component("src/components/index.tsx"));
        assert!(!parsed.is_component("src/components/Button.stories.tsx"));
        assert!(!parsed.is_component("src/components/Button.test.tsx"));
        assert!(!parsed.is_component("src/pages/Home.tsx"));
        assert!(parsed.is_story("src/components/Button.stories.tsx"));
        let error = settings(json!({"test": "npm test"})).unwrap_err();
        assert!(error.message.contains("needs a `build` command"), "{error}");
    }

    #[test]
    fn a_wrong_shape_refuses_with_the_fix() {
        for (value, needle) in [
            (json!([]), "must be an object"),
            (
                json!({"build": "x", "watch": true}),
                "Unknown key `packs.storybook.watch`",
            ),
            (json!({"build": "  "}), "build must be one command"),
            (json!({"build": "a\nb"}), "build must be one command"),
            (json!({"build": "x", "test": 3}), "test must be one command"),
            (
                json!({"build": "x", "components": []}),
                "components must be a nonempty list",
            ),
            (
                json!({"build": "x", "stories": ["../x/*.tsx"]}),
                "not a relative path glob",
            ),
        ] {
            let error = settings(value.clone()).unwrap_err();
            assert!(error.message.contains(needle), "{value}: {error}");
        }
    }
}
