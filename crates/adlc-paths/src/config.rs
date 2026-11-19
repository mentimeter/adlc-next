//! The repository settings the path rules read: `.adlc/config.json`.

use serde_json::Value;
use std::fmt;
use std::io::ErrorKind;
use std::path::Path;

/// The key of the harness-owned patterns in `.adlc/config.json`.
pub const HARNESS_OWNED_KEY: &str = "harnessOwned";

/// Where the file is, relative to the repository root.
const FILE: &str = ".adlc/config.json";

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

fn error(message: String) -> ConfigError {
    ConfigError { message }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PlanReview {
    pub team: bool,
    pub reviewers: Vec<String>,
}

impl PlanReview {
    pub fn from_config(config: &Value) -> Result<Self, ConfigError> {
        let Some(value) = config.get("planReview") else {
            return Ok(Self::default());
        };
        let fix = |key, expected| error(format!("{FILE}: set {key} to {expected}, or remove it."));
        let fields = value
            .as_object()
            .ok_or_else(|| fix("planReview", "an object with team and reviewers"))?;
        let mut review = Self::default();
        for (key, value) in fields {
            match key.as_str() {
                "team" => {
                    review.team = value
                        .as_bool()
                        .ok_or_else(|| fix("planReview.team", "a boolean"))?;
                }
                "reviewers" => {
                    let invalid = || {
                        fix(
                            "planReview.reviewers",
                            "a list of at most 15 distinct GitHub logins",
                        )
                    };
                    let logins = value
                        .as_array()
                        .filter(|list| list.len() <= 15)
                        .ok_or_else(invalid)?;
                    for value in logins {
                        let login = value
                            .as_str()
                            .filter(|s| github_login(s))
                            .ok_or_else(invalid)?;
                        if review
                            .reviewers
                            .iter()
                            .any(|name| name.eq_ignore_ascii_case(login))
                        {
                            return Err(invalid());
                        }
                        review.reviewers.push(login.into());
                    }
                }
                other => {
                    return Err(error(format!(
                        "{FILE}: unknown key planReview.{other}. Remove it; use only team and reviewers."
                    )));
                }
            }
        }
        Ok(review)
    }
}

fn github_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The harness-owned patterns in the text of the config file; `None` is a
/// missing file, which holds no patterns.
pub fn harness_owned(config_json: Option<&str>) -> Result<Vec<String>, ConfigError> {
    let Some(text) = config_json else {
        return Ok(Vec::new());
    };
    let value: Value = serde_json::from_str(text).map_err(|e| {
        error(format!(
            "{FILE} is not valid JSON ({e}). Fix the file, or delete it to use the defaults."
        ))
    })?;
    let Some(object) = value.as_object() else {
        return Err(error(format!(
            "{FILE} must hold one JSON object. Wrap its content in {{ }}."
        )));
    };
    let Some(value) = object.get(HARNESS_OWNED_KEY) else {
        return Ok(Vec::new());
    };
    let list_error = || {
        error(format!(
            "{FILE}: \"{HARNESS_OWNED_KEY}\" must be a list of path patterns, such as \
             [\".harness/scratch/**\"]. Change the value, or remove the key."
        ))
    };
    let items = value.as_array().ok_or_else(list_error)?;
    let mut patterns = Vec::new();
    for item in items {
        let pattern = item.as_str().ok_or_else(list_error)?;
        check_pattern(pattern)?;
        patterns.push(pattern.to_string());
    }
    Ok(patterns)
}

/// A pattern is relative to the repository root, so it may not be empty, start
/// with `/` or `./`, or have a `..` part.
fn check_pattern(pattern: &str) -> Result<(), ConfigError> {
    let problem = if pattern.is_empty() {
        "is empty"
    } else if pattern.starts_with('/') {
        "starts with `/`"
    } else if pattern.starts_with("./") {
        "starts with `./`"
    } else if pattern.split('/').any(|part| part == "..") {
        "has a `..` part"
    } else {
        return Ok(());
    };
    Err(error(format!(
        "{FILE}: the pattern \"{pattern}\" in \"{HARNESS_OWNED_KEY}\" {problem}. \
         Write it relative to the repository root, such as \".harness/scratch/**\"."
    )))
}

/// Validate a repository-relative glob with slash separators.
pub fn relative_pattern(pattern: &str) -> Result<(), ConfigError> {
    check_pattern(pattern)?;
    if pattern.contains(['\\', ':', '\0'])
        || pattern
            .split('/')
            .any(|part| part.is_empty() || part == ".")
    {
        return Err(error(format!(
            "{FILE}: write {pattern:?} as a relative path glob with slash separators."
        )));
    }
    Ok(())
}

/// Reads a nested list of repository-relative patterns. Missing keys hold no patterns.
pub fn patterns_at(config_json: Option<&str>, keys: &[&str]) -> Result<Vec<String>, ConfigError> {
    let Some(text) = config_json else {
        return Ok(Vec::new());
    };
    let mut value: Value =
        serde_json::from_str(text).map_err(|e| error(format!("Fix {FILE}: {e}.")))?;
    for key in keys {
        let object = value
            .as_object()
            .ok_or_else(|| error(format!("{FILE}: make {} an object.", keys.join("."))))?;
        let Some(child) = object.get(*key) else {
            return Ok(Vec::new());
        };
        value = child.clone();
    }
    let list = value.as_array().ok_or_else(|| {
        error(format!(
            "{FILE}: make {} a list of path patterns.",
            keys.join(".")
        ))
    })?;
    list.iter()
        .map(|item| {
            let pattern = item.as_str().ok_or_else(|| {
                error(format!(
                    "{FILE}: use string path patterns in {}.",
                    keys.join(".")
                ))
            })?;
            relative_pattern(pattern)?;
            Ok(pattern.to_string())
        })
        .collect()
}

/// The harness-owned patterns of the repository at `root`. A missing file
/// holds none.
pub fn load_harness_owned(root: &Path) -> Result<Vec<String>, ConfigError> {
    let path = root.join(".adlc").join("config.json");
    match std::fs::read_to_string(&path) {
        Ok(text) => harness_owned(Some(&text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(error(format!(
            "cannot read {FILE} ({e}). Check that it is a readable file in {}.",
            root.display()
        ))),
    }
}
