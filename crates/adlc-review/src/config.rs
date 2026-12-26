use crate::{Result, findings::Severity};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Default)]
pub struct Rules {
    pub paths: Vec<String>,
    pub files: Option<u64>,
    pub modules: Option<u64>,
}
#[derive(Debug)]
pub struct Settings {
    pub rounds: u8,
    /// The repository default of `review.autofix`, or `None` when the config does not set it.
    pub autofix: Option<Autofix>,
    pub reviewers: BTreeMap<String, Rules>,
    /// `review.largeFileLines`: the limit of non-blank lines for the large-file note, or
    /// `None` when the config does not set it (contract §6, "Review: large files that grow").
    pub large_file_lines: Option<u64>,
    /// `review.maxReopens`: the most times a review-like step may reopen after it passed, and
    /// the most fix-review passes in one round. Default 2 (contract §6, "Review: rounds").
    pub max_reopens: u8,
    /// `review.timeoutSeconds`: the time limit of a reviewer role that has a fallback model,
    /// in seconds. Default 600 (contract §6, "Review: routes for reviewers").
    pub timeout_seconds: u64,
}
/// The `review.autofix` level: the lowest severity that the verifier checks and the fixer
/// fixes. Findings below it become follow-ups (contract §6, "Review: rounds").
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Autofix {
    High,
    #[default]
    Medium,
    Low,
}
impl Autofix {
    pub const VALUES: [&'static str; 3] = ["high", "medium", "low"];
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "high" => Some(Self::High),
            "medium" => Some(Self::Medium),
            "low" => Some(Self::Low),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }
    /// The lowest severity at this level.
    pub fn floor(self) -> Severity {
        match self {
            Self::High => Severity::High,
            Self::Medium => Severity::Medium,
            Self::Low => Severity::Low,
        }
    }
    /// The verifier checks this finding and the fixer fixes it when confirmed.
    pub fn covers(self, severity: Severity) -> bool {
        severity >= self.floor()
    }
}
/// The `review.autofix` value of a config object, without the other review keys.
/// A run reads it from the run base at start.
pub fn autofix(value: &Value) -> Result<Option<Autofix>> {
    let Some(value) = value.get("review").and_then(|review| review.get("autofix")) else {
        return Ok(None);
    };
    value
        .as_str()
        .and_then(Autofix::parse)
        .map(Some)
        .ok_or_else(|| invalid("review.autofix", "Use high, medium or low"))
}
fn invalid(key: &str, fix: &str) -> String {
    format!("Invalid {key}. {fix} in .adlc/config.json and retry.")
}
pub fn parse(value: &Value) -> Result<Settings> {
    let mut settings = Settings {
        rounds: 2,
        autofix: None,
        reviewers: BTreeMap::new(),
        large_file_lines: None,
        max_reopens: 2,
        timeout_seconds: 600,
    };
    let root = value
        .as_object()
        .ok_or_else(|| invalid("review settings", "Use a JSON object"))?;
    let Some(review) = root.get("review") else {
        return Ok(settings);
    };
    let review = review
        .as_object()
        .ok_or_else(|| invalid("review", "Use an object"))?;
    for key in review.keys() {
        if ![
            "rounds",
            "autofix",
            "reviewers",
            "lintRules",
            "evalMaxCost",
            "largeFileLines",
            "maxReopens",
            "timeoutSeconds",
            "reviewerTimeoutSeconds",
        ]
        .contains(&key.as_str())
        {
            return Err(invalid(&format!("review.{key}"), "Remove the unknown key"));
        }
    }
    if review
        .get("lintRules")
        .is_some_and(|value| !value.is_boolean())
    {
        return Err(invalid(
            "review.lintRules",
            "Use true or false (team lint rules are on by default)",
        ));
    }
    if let Some(rounds) = review.get("rounds") {
        settings.rounds = rounds
            .as_u64()
            .filter(|n| (1..=5).contains(n))
            .ok_or_else(|| invalid("review.rounds", "Use an integer from 1 to 5"))?
            as u8;
    }
    if let Some(lines) = review.get("largeFileLines") {
        settings.large_file_lines = Some(
            lines
                .as_u64()
                .filter(|n| (1..=1_000_000).contains(n))
                .ok_or_else(|| {
                    invalid("review.largeFileLines", "Use an integer from 1 to 1000000")
                })?,
        );
    }
    if let Some(reopens) = review.get("maxReopens") {
        settings.max_reopens = reopens
            .as_u64()
            .filter(|n| *n <= 20)
            .ok_or_else(|| invalid("review.maxReopens", "Use an integer from 0 to 20"))?
            as u8;
    }
    let timeout = review
        .get("timeoutSeconds")
        .or_else(|| review.get("reviewerTimeoutSeconds"));
    if let Some(seconds) = timeout {
        settings.timeout_seconds = seconds
            .as_u64()
            .filter(|n| (1..=86_400).contains(n))
            .ok_or_else(|| invalid("review.timeoutSeconds", "Use an integer from 1 to 86400"))?;
    }
    settings.autofix = autofix(value)?;
    let Some(reviewers) = review.get("reviewers") else {
        return Ok(settings);
    };
    let reviewers = reviewers
        .as_object()
        .ok_or_else(|| invalid("review.reviewers", "Use an object"))?;
    for (id, rules) in reviewers {
        let key = format!("review.reviewers.{id}");
        if id == "spec-diff"
            && let Some(field) = rules.as_object().and_then(|rules| {
                rules
                    .keys()
                    .find(|field| matches!(field.as_str(), "files" | "modules"))
            })
        {
            return Err(invalid(
                &format!("{key}.{field}"),
                "Move this limit to signals.wide-change",
            ));
        }
        let when = crate::reviewers::all()
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| s.when.as_ref())
            .ok_or_else(|| invalid(&key, "Use a reviewer with path rules"))?;
        let rules = rules
            .as_object()
            .ok_or_else(|| invalid(&key, "Use an object"))?;
        let mut parsed = Rules::default();
        for (field, value) in rules {
            let key = format!("{key}.{field}");
            match field.as_str() {
                "paths" if when.repo_paths => {
                    let paths = value
                        .as_array()
                        .ok_or_else(|| invalid(&key, "Use an array of relative glob strings"))?;
                    for path in paths {
                        let path = path.as_str().filter(|p| adlc_signals::reviewers::valid_pattern(p)).ok_or_else(|| invalid(&key, "Use nonempty relative glob strings without dot components or backslashes"))?;
                        parsed.paths.push(path.into());
                    }
                }
                "files" | "modules"
                    if (field == "files" && when.files.is_some())
                        || (field == "modules" && when.modules.is_some()) =>
                {
                    let n = value
                        .as_u64()
                        .filter(|n| (1..=10000).contains(n))
                        .ok_or_else(|| invalid(&key, "Use an integer from 1 to 10000"))?;
                    if field == "files" {
                        parsed.files = Some(n);
                    } else {
                        parsed.modules = Some(n);
                    }
                }
                _ => return Err(invalid(&key, "Remove the unsupported key")),
            }
        }
        settings.reviewers.insert(id.clone(), parsed);
    }
    Ok(settings)
}
pub fn rounds(top: &Path) -> Result<u8> {
    let text = match adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(2),
        Err(_) => return Err(invalid("review settings", "Make the config readable")),
    };
    let value =
        serde_json::from_str(&text).map_err(|_| invalid("review settings", "Fix the JSON"))?;
    Ok(parse(&value)?.rounds)
}

/// The text of `.adlc/config.json` in the run base `base`, or `None` when the base has none.
/// Settings that a change must not loosen for itself, such as model roles, come from here.
pub fn text_at_base(top: &Path, base: &str) -> Result<Option<String>> {
    tree_text(top, base).map_err(|error| {
        let short = base.chars().take(8).collect::<String>();
        match error {
            TreeError::Read(detail) => format!("{detail} (base {short}). Fetch the missing objects: run `git fetch --refetch --no-filter origin`, then retry done."),
            TreeError::Content(detail) => format!("{detail} (base {short}). Read .adlc/config.json at that base, fix it on the base branch and start a new run."),
        }
    })
}
/// Check the review settings in the run base and in the working tree. `review.rounds` stays
/// a valid key, but it no longer changes a run: review runs one round of reviewers.
pub fn check_at(top: &Path, base: &str) -> Result<()> {
    at_tree(top, base, "base")?;
    rounds(top).map(drop)
}
/// Read the exact snapshot and name the place where settings must be repaired.
pub fn at_tree(top: &Path, tree: &str, place: &str) -> Result<Settings> {
    tree_value(top, tree).and_then(|value| parse(&value).map_err(TreeError::Content)).map_err(|error| {
        let short = tree.chars().take(8).collect::<String>();
        let detail = match error {
            TreeError::Read(detail) => return format!("{detail} ({place} {short}). Fetch the missing objects: run `git fetch --refetch --no-filter origin`, then retry done."),
            TreeError::Content(detail) => detail,
        };
        let detail = detail.trim_end_matches(" in .adlc/config.json and retry.");
        if place == "base" {
            format!("{detail} (base {short}). Read .adlc/config.json at that base, fix it on the base branch and start a new run.")
        } else {
            format!("{detail} ({place} {short}). Fix .adlc/config.json in the {place} and retry.")
        }
    })
}
enum TreeError {
    Read(String),
    Content(String),
}
fn tree_value(top: &Path, tree: &str) -> std::result::Result<Value, TreeError> {
    match tree_text(top, tree)? {
        None => Ok(serde_json::json!({})),
        Some(text) => serde_json::from_str(&text)
            .map_err(|_| TreeError::Content("Invalid JSON in .adlc/config.json".into())),
    }
}
/// The text of `.adlc/config.json` in `tree`, or `None` when the tree has no such file.
/// Each read names an object by full id, and `-z` lets the request's object batch answer it.
fn tree_text(top: &Path, tree: &str) -> std::result::Result<Option<String>, TreeError> {
    crate::snapshot::object(tree)
        .map_err(|error| TreeError::Read(format!("Invalid review tree id: {error}")))?;
    let directory =
        crate::snapshot::text(top, &["ls-tree", "-z", tree, "--", ".adlc"]).map_err(|error| {
            TreeError::Read(format!(
                "Cannot read the config directory objects with git ls-tree {tree} -- .adlc: {error}"
            ))
        })?;
    if directory.is_empty() {
        return Ok(None);
    }
    let parts = directory.split_whitespace().collect::<Vec<_>>();
    if parts.len() != 4 || parts[0] != "040000" || parts[1] != "tree" {
        return Err(TreeError::Content(
            "Restore .adlc as a regular directory".into(),
        ));
    }
    let entry = crate::snapshot::text(top, &["ls-tree", "-z", parts[2], "--", "config.json"])
        .map_err(|error| {
            TreeError::Read(format!(
                "Cannot read the config entry objects with git ls-tree {} -- config.json: {error}",
                parts[2]
            ))
        })?;
    if entry.is_empty() {
        return Ok(None);
    }
    let parts = entry.split_whitespace().collect::<Vec<_>>();
    if parts.len() != 4 || !["100644", "100755"].contains(&parts[0]) || parts[1] != "blob" {
        return Err(TreeError::Content(
            "Restore .adlc/config.json as a regular file".into(),
        ));
    }
    crate::snapshot::text(top, &["cat-file", "blob", parts[2]])
        .map(Some)
        .map_err(|error| {
            TreeError::Read(format!(
                "Cannot read the config blob with git cat-file blob {}: {error}",
                parts[2]
            ))
        })
}
