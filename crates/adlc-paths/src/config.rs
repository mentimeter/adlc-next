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

/// Fold case and whitespace without dropping whitespace at the ends of a token.
pub fn normalize_skip_text(text: &str) -> String {
    let mut whitespace = false;
    text.chars()
        .filter_map(|c| {
            let was_whitespace = std::mem::replace(&mut whitespace, c.is_whitespace());
            if whitespace {
                (!was_whitespace).then_some(' ')
            } else {
                Some(c.to_ascii_lowercase())
            }
        })
        .collect()
}

/// How the guard treats a configured test command with no filter at a builder step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BroadTestCommand {
    /// Skip the command and answer with the limited command.
    #[default]
    Skip,
    /// Let the command run with a warning.
    Warn,
    /// Let the command run with no warning.
    Allow,
}

impl BroadTestCommand {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "skip" => Some(Self::Skip),
            "warn" => Some(Self::Warn),
            "allow" => Some(Self::Allow),
            _ => None,
        }
    }
}

/// `test.broadCommand` in the text of a `.adlc/config.json`: `skip` by default.
pub fn broad_test_command_from(text: &str) -> Result<BroadTestCommand, ConfigError> {
    let config: Value = serde_json::from_str(text)
        .map_err(|e| error(format!(".adlc/config.json: Invalid JSON: {e}.")))?;
    let Some(value) = config.get("test").and_then(|test| test.get("broadCommand")) else {
        return Ok(BroadTestCommand::Skip);
    };
    value
        .as_str()
        .and_then(BroadTestCommand::parse)
        .ok_or_else(|| {
            error(format!(
                ".adlc/config.json: test.broadCommand is {value}. Set it to \"skip\", \"warn\" or \"allow\", or remove it."
            ))
        })
}

/// The automatic agent rounds for one cause after planning when `rounds.perCause` is absent.
pub const ROUNDS_PER_CAUSE_DEFAULT: u32 = 2;
/// The automatic agent rounds in one run when `rounds.perRun` is absent.
pub const ROUNDS_PER_RUN_DEFAULT: u32 = 8;
/// The most rounds that `rounds.perCause` or `rounds.perRun` may allow.
pub const ROUNDS_MAX: u32 = 50;

/// The most US dollars that `rounds.maxCostUsd` may set.
pub const MAX_COST_USD: f64 = 1_000_000.0;

/// The limits of the automatic agent rounds after planning: `rounds` in `.adlc/config.json`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoundLimits {
    pub per_cause: u32,
    pub per_run: u32,
    /// The run's cost in US dollars above which the core gives no more rounds. None by default.
    pub max_cost_usd: Option<f64>,
}

impl Default for RoundLimits {
    fn default() -> Self {
        Self {
            per_cause: ROUNDS_PER_CAUSE_DEFAULT,
            per_run: ROUNDS_PER_RUN_DEFAULT,
            max_cost_usd: None,
        }
    }
}

/// `rounds.perCause` and `rounds.perRun`: how many automatic agent rounds the core gives after
/// planning, for one cause and in the whole run. `rounds.maxCostUsd`: the run's cost in US
/// dollars above which the core gives no more rounds.
pub fn round_limits(config: &Value) -> Result<RoundLimits, ConfigError> {
    let Some(section) = config.get("rounds") else {
        return Ok(RoundLimits::default());
    };
    let Some(section) = section.as_object() else {
        return Err(error(format!(
            "{FILE}: set rounds to an object with perCause, perRun and maxCostUsd, or remove it."
        )));
    };
    if let Some(key) = section
        .keys()
        .find(|key| !matches!(key.as_str(), "perCause" | "perRun" | "maxCostUsd"))
    {
        return Err(error(format!(
            "{FILE}: unknown key rounds.{key}. Remove it; use only perCause, perRun and maxCostUsd."
        )));
    }
    let max_cost_usd = match section.get("maxCostUsd") {
        None => None,
        Some(value) => Some(
            value
                .as_f64()
                .filter(|usd| *usd > 0.0 && *usd <= MAX_COST_USD)
                .ok_or_else(|| {
                    error(format!(
                        "{FILE}: set rounds.maxCostUsd to a number of US dollars above 0 and at most {MAX_COST_USD}, or remove it."
                    ))
                })?,
        ),
    };
    let read = |key: &str, default: u32| match section.get(key) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=u64::from(ROUNDS_MAX)).contains(n))
            .map(|n| n as u32)
            .ok_or_else(|| {
                error(format!(
                    "{FILE}: set rounds.{key} to an integer from 1 to {ROUNDS_MAX}, or remove it."
                ))
            }),
    };
    Ok(RoundLimits {
        per_cause: read("perCause", ROUNDS_PER_CAUSE_DEFAULT)?,
        per_run: read("perRun", ROUNDS_PER_RUN_DEFAULT)?,
        max_cost_usd,
    })
}

/// The feedback rounds a run may take when `pullRequest.feedbackRounds` is absent.
pub const FEEDBACK_ROUNDS_DEFAULT: u8 = 10;
/// The most feedback rounds that `pullRequest.feedbackRounds` may allow.
pub const FEEDBACK_ROUNDS_MAX: u8 = 20;

/// `pullRequest.feedbackRounds`: how many feedback rounds one run may take.
pub fn pull_request_feedback_rounds(config: &Value) -> Result<u8, ConfigError> {
    // The section's other keys and its shape are checked with the skip tokens.
    pull_request_skip_tokens(config)?;
    match config.get("pullRequest").and_then(|section| section.get("feedbackRounds")) {
        None => Ok(FEEDBACK_ROUNDS_DEFAULT),
        Some(value) => value
            .as_u64()
            .filter(|n| (1..=u64::from(FEEDBACK_ROUNDS_MAX)).contains(n))
            .map(|n| n as u8)
            .ok_or_else(|| {
                error(format!(
                    "{FILE}: set pullRequest.feedbackRounds to an integer from 1 to {FEEDBACK_ROUNDS_MAX}, or remove it."
                ))
            }),
    }
}

/// `pullRequest.earlyDraft`: whether the core opens a draft pull request before review. The
/// default is `true`.
pub fn pull_request_early_draft(config: &Value) -> Result<bool, ConfigError> {
    // The section's other keys and its shape are checked with the skip tokens.
    pull_request_skip_tokens(config)?;
    Ok(config
        .get("pullRequest")
        .and_then(|section| section.get("earlyDraft"))
        .and_then(Value::as_bool)
        .unwrap_or(true))
}

/// The most characters of `pullRequest.titlePattern`.
pub const TITLE_PATTERN_MAX: usize = 200;

/// Whether `value` is text of 1 to `max` characters on one line: not blank, and with no control
/// character or line separator.
fn one_line(value: &Value, max: usize) -> Option<String> {
    value
        .as_str()
        .filter(|text| {
            !text.trim().is_empty()
                && text.chars().count() <= max
                && !text
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        })
        .map(str::to_owned)
}

/// `pullRequest.titlePattern`: the regular expression that a pull request title must match.
/// This reader checks the shape only; the core compiles the pattern.
pub fn pull_request_title_pattern(config: &Value) -> Result<Option<String>, ConfigError> {
    // The section's other keys and its shape are checked with the skip tokens.
    pull_request_skip_tokens(config)?;
    match config.get("pullRequest").and_then(|section| section.get("titlePattern")) {
        None => Ok(None),
        Some(value) => one_line(value, TITLE_PATTERN_MAX).map(Some).ok_or_else(|| {
            error(format!(
                "{FILE}: set pullRequest.titlePattern to a regular expression of 1 to {TITLE_PATTERN_MAX} characters on one line, or remove it."
            ))
        }),
    }
}

/// The most characters of the repository's `pullRequest.titleRule`.
pub const TITLE_RULE_MAX: usize = 200;

/// The repository's `pullRequest.titleRule`: a sentence that the agent applies to each pull
/// request title. It wins over the owner's personal title rule.
pub fn pull_request_title_rule(config: &Value) -> Result<Option<String>, ConfigError> {
    pull_request_skip_tokens(config)?;
    match config.get("pullRequest").and_then(|section| section.get("titleRule")) {
        None => Ok(None),
        Some(value) => one_line(value, TITLE_RULE_MAX).map(Some).ok_or_else(|| {
            error(format!(
                "{FILE}: set pullRequest.titleRule to one line of 1 to {TITLE_RULE_MAX} characters, or remove it."
            ))
        }),
    }
}

/// `commit.subjectPattern`: the regular expression that the subject of each commit of a run must
/// match. This reader checks the shape only; the core compiles the pattern.
pub fn commit_subject_pattern(config: &Value) -> Result<Option<String>, ConfigError> {
    let Some(section) = config.get("commit") else {
        return Ok(None);
    };
    let fields = section
        .as_object()
        .ok_or_else(|| error(format!("{FILE}: set commit to an object, or remove it.")))?;
    if let Some(key) = fields.keys().find(|key| *key != "subjectPattern") {
        return Err(error(format!(
            "{FILE}: unknown key commit.{key}. Remove it; use only subjectPattern."
        )));
    }
    match fields.get("subjectPattern") {
        None => Ok(None),
        Some(value) => one_line(value, TITLE_PATTERN_MAX).map(Some).ok_or_else(|| {
            error(format!(
                "{FILE}: set commit.subjectPattern to a regular expression of 1 to {TITLE_PATTERN_MAX} characters on one line, or remove it."
            ))
        }),
    }
}

/// How often a run publishes pull request artifacts: the value of `pullRequest.artifacts`.
/// The levels are ordered: each one publishes at least what the one before it publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum ArtifactsLevel {
    /// No artifact.
    #[default]
    Off,
    /// The run report only on an exception, and the tour only for a complex change.
    Complex,
    /// The run report only on an exception, and the tour for a change of medium complexity or more.
    Most,
    /// The run report on every run, and the tour on every code change.
    Every,
}

impl ArtifactsLevel {
    /// Every level, in order.
    pub const ALL: [Self; 4] = [Self::Off, Self::Complex, Self::Most, Self::Every];

    /// The level that `text` names, or `None`.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == text)
    }

    /// The setting value of the level.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Complex => "complex",
            Self::Most => "most",
            Self::Every => "every",
        }
    }

    /// The meter of the level: one filled dot for each step above `off`.
    pub fn meter(self) -> &'static str {
        match self {
            Self::Off => "○○○",
            Self::Complex => "●○○",
            Self::Most => "●●○",
            Self::Every => "●●●",
        }
    }
}

/// The fix that a value of `pullRequest.artifacts` that is not a level names.
const ARTIFACTS_FIX: &str =
    "set pullRequest.artifacts to off, complex, most or every, or remove it.";

/// `pullRequest.artifacts`: how often the repository publishes the run's pull request
/// artifacts, or `None` when the config does not say.
pub fn pull_request_artifacts(config: &Value) -> Result<Option<ArtifactsLevel>, ConfigError> {
    // The section's other keys and its shape are checked with the skip tokens.
    pull_request_skip_tokens(config)?;
    Ok(config
        .get("pullRequest")
        .and_then(|section| section.get("artifacts"))
        .and_then(Value::as_str)
        .and_then(ArtifactsLevel::parse))
}

/// The most hosts in `links.allowedHosts`, and in `links.publicHosts`.
pub const LINKS_ALLOWED_HOSTS_MAX: usize = 50;

/// `links.allowedHosts`: the hosts whose links the planner reads without an owner question,
/// besides the core's known hosts. Each host is in lower case. The personal settings file
/// holds a record with the same shape.
pub fn links_allowed_hosts(config: &Value) -> Result<Vec<String>, ConfigError> {
    Ok(links_hosts(config, "allowedHosts")?.unwrap_or_default())
}

/// `links.publicHosts`: the hosts whose links text that the core commits may hold. `None` when
/// the repository did not opt in. Each other link becomes `[private link]`. Each host is in
/// lower case, and an empty list makes every link private.
pub fn links_public_hosts(config: &Value) -> Result<Option<Vec<String>>, ConfigError> {
    links_hosts(config, "publicHosts")
}

/// One host list of the `links` section, or `None` when the key is absent. It also refuses
/// the section's unknown keys.
fn links_hosts(config: &Value, key: &str) -> Result<Option<Vec<String>>, ConfigError> {
    let Some(section) = config.get("links") else {
        return Ok(None);
    };
    let fields = section
        .as_object()
        .ok_or_else(|| error(format!("{FILE}: set links to an object, or remove it.")))?;
    if let Some(other) = fields
        .keys()
        .find(|name| !matches!(name.as_str(), "allowedHosts" | "publicHosts"))
    {
        return Err(error(format!(
            "{FILE}: unknown key links.{other}. Remove it; use only allowedHosts and publicHosts."
        )));
    }
    let Some(value) = fields.get(key) else {
        return Ok(None);
    };
    let invalid = || {
        error(format!(
            "{FILE}: set links.{key} to a list of at most {LINKS_ALLOWED_HOSTS_MAX} distinct host names, such as \"docs.example.com\", without a scheme, a port or a path, or remove it."
        ))
    };
    let mut hosts: Vec<String> = Vec::new();
    for host in value
        .as_array()
        .filter(|list| list.len() <= LINKS_ALLOWED_HOSTS_MAX)
        .ok_or_else(invalid)?
    {
        let host = host
            .as_str()
            .map(str::to_ascii_lowercase)
            .filter(|host| host_name(host))
            .ok_or_else(invalid)?;
        if hosts.contains(&host) {
            return Err(invalid());
        }
        hosts.push(host);
    }
    Ok(Some(hosts))
}

/// A DNS name in lower case: labels of 1 to 63 letters, digits and inner hyphens, joined by dots,
/// at most 253 characters. `links.allowedHosts` holds only such names.
pub fn host_name(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// The most characters of `screenshots.comment`.
pub const SCREENSHOTS_COMMENT_MAX: usize = 200;

/// `screenshots.comment`: the pull request comment that starts the repository's own
/// screenshot tool, or `None` when the repository declares none.
pub fn screenshots_comment(config: &Value) -> Result<Option<String>, ConfigError> {
    let Some(section) = config.get("screenshots") else {
        return Ok(None);
    };
    let fields = section.as_object().ok_or_else(|| {
        error(format!(
            "{FILE}: set screenshots to an object, or remove it."
        ))
    })?;
    if let Some(key) = fields.keys().find(|key| *key != "comment") {
        return Err(error(format!(
            "{FILE}: unknown key screenshots.{key}. Remove it; use only comment."
        )));
    }
    match fields.get("comment") {
        None => Ok(None),
        Some(value) => value
            .as_str()
            .map(str::trim)
            .filter(|comment| {
                (1..=SCREENSHOTS_COMMENT_MAX).contains(&comment.chars().count())
                    && !comment.chars().any(|c| {
                        c.is_control() || matches!(c, '`' | '\u{2028}' | '\u{2029}')
                    })
            })
            .map(|comment| Some(comment.to_owned()))
            .ok_or_else(|| {
                error(format!(
                    "{FILE}: set screenshots.comment to one line of 1 to {SCREENSHOTS_COMMENT_MAX} characters without a backtick, or remove it."
                ))
            }),
    }
}

pub fn pull_request_skip_tokens(config: &Value) -> Result<Vec<String>, ConfigError> {
    let Some(section) = config.get("pullRequest") else {
        return Ok(Vec::new());
    };
    let fields = section.as_object().ok_or_else(|| {
        error(format!(
            "{FILE}: set pullRequest to an object, or remove it."
        ))
    })?;
    let mut tokens = Vec::new();
    for (key, value) in fields {
        if key == "feedbackRounds" || key == "titlePattern" || key == "titleRule" {
            continue;
        }
        if key == "earlyDraft" {
            if !value.is_boolean() {
                return Err(error(format!(
                    "{FILE}: set pullRequest.earlyDraft to true or false, or remove it."
                )));
            }
            continue;
        }
        if key == "artifacts" {
            if value.as_str().and_then(ArtifactsLevel::parse).is_none() {
                return Err(error(format!("{FILE}: {ARTIFACTS_FIX}")));
            }
            continue;
        }
        if key != "skipTokens" {
            return Err(error(format!(
                "{FILE}: unknown key pullRequest.{key}. Remove it; use only skipTokens, feedbackRounds, titlePattern, titleRule, artifacts and earlyDraft."
            )));
        }
        let invalid = || {
            error(format!(
                "{FILE}: set pullRequest.skipTokens to a list of at most 20 distinct tokens, each 3 to 64 characters after trimming spaces, on one line without control characters, or remove it."
            ))
        };
        for token in value
            .as_array()
            .filter(|list| list.len() <= 20)
            .ok_or_else(invalid)?
        {
            let token = token
                .as_str()
                .filter(|s| {
                    !s.chars()
                        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
                })
                .map(str::trim)
                .filter(|s| (3..=64).contains(&s.chars().count()))
                .ok_or_else(invalid)?;
            let token = normalize_skip_text(token);
            if tokens.contains(&token) {
                return Err(invalid());
            }
            tokens.push(token);
        }
    }
    Ok(tokens)
}

fn error(message: String) -> ConfigError {
    ConfigError { message }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct PlanReview {
    pub team: bool,
    pub reviewers: Vec<String>,
    /// `planReview.diagram`: how often the agent draws an architecture diagram of the planned
    /// change beside the plan approval, or `None` when the config does not say.
    pub diagram: Option<ArtifactsLevel>,
}

impl PlanReview {
    pub fn from_config(config: &Value) -> Result<Self, ConfigError> {
        let Some(value) = config.get("planReview") else {
            return Ok(Self::default());
        };
        let fix = |key, expected| error(format!("{FILE}: set {key} to {expected}, or remove it."));
        let fields = value
            .as_object()
            .ok_or_else(|| fix("planReview", "an object with team, reviewers and diagram"))?;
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
                "diagram" => {
                    review.diagram = Some(
                        value
                            .as_str()
                            .and_then(ArtifactsLevel::parse)
                            .ok_or_else(|| {
                                fix("planReview.diagram", "off, complex, most or every")
                            })?,
                    );
                }
                other => {
                    return Err(error(format!(
                        "{FILE}: unknown key planReview.{other}. Remove it; use only team, reviewers and diagram."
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

/// The harness-owned folders of the config file. Each pattern passes the
/// checks of [`harness_owned`] and names a folder: its first part is a plain
/// name without wildcards, and it is not `.git` or `.adlc`. So a pattern
/// cannot match every path, a whole top-level wildcard, git metadata or run
/// files.
pub fn harness_owned_folders(config_json: Option<&str>) -> Result<Vec<String>, ConfigError> {
    let patterns = harness_owned(config_json)?;
    for pattern in &patterns {
        let first = pattern.split('/').next().unwrap_or_default();
        let problem = if first.contains(['*', '?', '[', ']', '{', '}', '!']) {
            "starts with a wildcard, so it can match source files"
        } else if first.eq_ignore_ascii_case(".git") || first.eq_ignore_ascii_case(".adlc") {
            "is inside `.git` or `.adlc`, which hold git data and run files"
        } else if first.is_empty() || first == "." {
            "names no folder"
        } else {
            continue;
        };
        return Err(error(format!(
            "{FILE}: the pattern \"{pattern}\" in \"{HARNESS_OWNED_KEY}\" {problem}. \
             Start it with a plain folder name for notes, such as \".harness/scratch/**\"."
        )));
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

/// The bytes of the file at `path`, read only when it is a regular file. A named pipe, a
/// device or a folder is refused with `InvalidInput` before a read can wait on it. A
/// missing file is `NotFound`, as for a plain read.
pub fn read_regular(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let refuse = || {
        std::io::Error::new(
            ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        )
    };
    if !std::fs::metadata(path)?.is_file() {
        return Err(refuse());
    }
    let mut file = std::fs::File::open(path)?;
    // The path can change between the check and the open, so check the open file too.
    if !file.metadata()?.is_file() {
        return Err(refuse());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The text of the file at `path`, read as [`read_regular`] reads it.
pub fn read_regular_to_string(path: &Path) -> std::io::Result<String> {
    String::from_utf8(read_regular(path)?)
        .map_err(|_| std::io::Error::new(ErrorKind::InvalidData, "the file is not UTF-8"))
}

/// The harness-owned folders in the working tree's config at `root`. A
/// missing file holds none. The guard of an open run reads the run base's
/// config instead.
pub fn load_harness_owned(root: &Path) -> Result<Vec<String>, ConfigError> {
    let path = root.join(".adlc").join("config.json");
    match read_regular_to_string(&path) {
        Ok(text) => harness_owned_folders(Some(&text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(error(format!(
            "cannot read {FILE} ({e}). Check that it is a readable file in {}.",
            root.display()
        ))),
    }
}
