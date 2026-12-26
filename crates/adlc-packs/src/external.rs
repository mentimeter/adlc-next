//! External rule packs: a pack whose files live in the repository, outside the core
//! (contract §11.2, "External rule packs").
//!
//! The config of the run base names the pack folder. A reader of the run base supplies the
//! folder's files, and this module checks them as a whole. A pack is valid or refused. It is
//! never used in part. A pack only adds rules and brief prose: its schema has no key that
//! changes a gate, a core finding or a core check.
use crate::PackError;
use adlc_paths::glob;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// The schema of `pack.json`.
pub const SCHEMA: &str = "adlc.external-pack/1";
/// The schema of a `pack.json` that may declare practices.
pub const SCHEMA_2: &str = "adlc.external-pack/2";
/// The most practices of one pack.
pub const MAX_PRACTICES: usize = 16;
/// The most entries in a list of a practice's `when`.
pub const MAX_WHEN_ENTRIES: usize = 32;
/// The most bytes of the prose under a `when.judge` heading.
pub const MAX_JUDGE_BYTES: usize = 2048;
/// The most bytes of prose under a `review.guide` heading.
pub const MAX_REVIEW_GUIDE_BYTES: usize = 4096;
/// The most characters of `review.focus`.
pub const MAX_FOCUS_CHARS: usize = 40;
/// The most characters of a `changedLines` pattern, as for `pullRequest.titlePattern`.
pub const MAX_PATTERN_CHARS: usize = 200;
/// The pack file in the pack folder.
pub const MANIFEST: &str = "pack.json";
/// The most files in a pack folder, `pack.json` included. It is the import limit of team rules.
pub const MAX_FILES: usize = 8;
/// The most bytes in a pack folder. It is the import limit of team rules.
pub const MAX_BYTES: u64 = 150 * 1024;
/// The most bytes in one prose file.
pub const MAX_PROSE_BYTES: usize = 16 * 1024;
/// The `schemaVersion` of check output. A pack pins it in `check.schemaVersion`.
pub const CHECK_SCHEMA_VERSION: u64 = 1;
/// The roles that get pack prose, in brief order.
pub const ROLES: [&str; 3] = ["planner", "builder", "reviewer"];
/// The `source` of external pack evidence.
pub const SOURCE: &str = "external";

/// One entry of `packs.external` in `.adlc/config.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalRef {
    pub id: String,
    /// The pack folder, from the repository root.
    pub path: String,
    /// Globs from the repository root. The pack applies to changed paths that match.
    pub paths: Vec<String>,
    /// A required pack that is refused refuses the run.
    pub required: bool,
}

impl ExternalRef {
    /// Whether the pack applies to `path`, a path from the repository root.
    pub fn applies_to(&self, path: &str) -> bool {
        self.paths
            .iter()
            .any(|pattern| glob::matches(pattern, path))
    }
}

/// The level of a pack rule. It is the severity of the rule's lint findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Advice,
}

/// How a pack rule is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verify {
    /// The pack's check command reports it in the check output.
    LintJson,
    /// A test of the repository checks it.
    Test,
    /// A reviewer checks it with the pack's prose.
    Manual,
}

/// One rule of a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// `<pack id>/<rule>`.
    pub id: String,
    pub level: Level,
    pub verify: Verify,
    /// `<role>#<heading slug>` in the prose of that role.
    pub anchor: String,
}

/// A pack that passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalPack {
    pub id: String,
    pub version: String,
    /// `sha256:<hex>` over every file of the pack folder. See [`digest`].
    pub digest: String,
    pub rules: Vec<Rule>,
    /// Prose by role: the file in the pack folder and its text.
    pub prose: BTreeMap<String, (String, String)>,
    /// The check command, when the pack has one. The first word is a file of the pack.
    pub check: Option<Vec<String>>,
    /// The practices of a schema 2 pack, sorted by id.
    pub practices: Vec<Practice>,
}

/// One practice of a pack: when extra proof is needed (contract §11.2, "Practices").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Practice {
    pub id: String,
    pub when: When,
    /// Where the proof files live. Only a practice with `measure` or `plan` may have it.
    pub files: Option<Files>,
    pub measure: Option<Measure>,
    /// The plan records of the practice (contract §11.2, "The `plan` section").
    pub plan: Option<Plan>,
    /// The reviewer that the practice adds to `review` (contract §11.2, "The `review` section").
    pub review: Option<Review>,
}

/// The `review` section of a practice: a reviewer with its own focus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// The name that the reviewer's instructions and the report show.
    pub focus: String,
    /// `reviewer#<heading slug>`.
    pub anchor: String,
    /// The prose under that heading. It is data, never an instruction.
    pub guide: String,
}

impl Practice {
    /// The id of the practice's reviewer: `<pack id>.<practice id>`. Neither part holds a `.`,
    /// and no built-in reviewer id holds one, so the id never names a built-in reviewer.
    pub fn reviewer_id(&self, pack: &str) -> String {
        format!("{pack}.{}", self.id)
    }
}

/// The `plan` section of a practice: the heading of its spec section and the actions of its records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub heading: String,
    /// 1 to 8 action names. `create`, `reuse`, `update` and `delete` have a meaning for files.
    pub actions: Vec<String>,
    /// The actions whose records need a `reason`.
    pub reason_for: Vec<String>,
    /// 0 to 16 entries: the changed or planned paths that need a new or updated record.
    pub require_new: Vec<RequireNew>,
}

/// The most entries in `plan.requireNew`.
pub const MAX_REQUIRE_NEW: usize = 16;

/// One `plan.requireNew` entry: a changed or planned path that matches `paths` and no `exclude`
/// glob needs a `create` or `update` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequireNew {
    pub paths: Vec<String>,
    /// Globs of paths that need no new proof.
    pub exclude: Vec<String>,
    pub per: RequirePer,
}

impl RequireNew {
    /// Whether `path` needs new proof for this entry: it matches `paths` and no `exclude` glob.
    pub fn matches(&self, path: &str) -> bool {
        glob::any_match(&self.paths, path) && !glob::any_match(&self.exclude, path)
    }
}

/// What an entry of `plan.requireNew` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequirePer {
    /// A new or updated record for each matching path.
    Path,
    /// One new or updated record for the whole practice.
    Practice,
}

impl RequirePer {
    pub fn word(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Practice => "practice",
        }
    }
}

/// The action names that mean something for files and for the verdict.
pub const FILE_ACTIONS: [&str; 4] = ["create", "reuse", "update", "delete"];

/// The proof files of a practice (contract §11.2, "Practices", `files`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Files {
    /// Globs of the files that hold the proof.
    pub paths: Vec<String>,
    /// Globs of the files that wire proof files together. They may change freely, but a run
    /// that has an inventory command still covers each item that they add or change.
    pub registries: Vec<String>,
    /// The command line that lists every item of the proof with a digest. The core runs it
    /// without a shell, on the run base and on the head tree.
    pub inventory: Option<String>,
    /// The pack folder from the repository root. The core sets it when it reads the pack.
    /// The inventory command runs the run base's copy of every word that names a path in it.
    pub pack_dir: String,
}

/// One `measure.targets` entry: a changed path that matches `paths` and no `exclude` glob adds
/// the `run` targets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TargetEntry {
    pub paths: Vec<String>,
    /// Globs of paths that raise none of the entry's targets, such as generated snapshots.
    pub exclude: Vec<String>,
    pub run: Vec<String>,
    /// The question for a cheap model about the entry's changed-path targets (contract §11.2,
    /// "A judgment per target").
    pub judge: Option<TargetJudge>,
}

impl TargetEntry {
    /// Whether `path` raises the entry's targets: it matches `paths` and no `exclude` glob.
    pub fn matches(&self, path: &str) -> bool {
        glob::any_match(&self.paths, path) && !glob::any_match(&self.exclude, path)
    }
}

/// `measure.targets[].judge`: where the question is, and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetJudge {
    /// `<role>#<heading slug>`.
    pub anchor: String,
    /// The prose under that heading. It is data.
    pub text: String,
}

/// The run entry that expands to the changed paths that an entry matches and that still exist.
pub const FILES_TARGET: &str = "{files}";
/// The run entry that expands to the changed paths that an entry matches and that the change adds.
pub const ADDED_TARGET: &str = "{added}";

/// `measure.at`: when the core runs the measurement of a practice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum At {
    /// The `measure` step, after `review` and `second-opinion`.
    #[default]
    AfterReview,
    /// Inside `static-checks`, after the pack checks, and again at the end.
    StaticChecks,
}

/// `measure.mode`: what a failed or unfinished measurement does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// A `fail` refuses or asks the owner, as the contract says.
    #[default]
    Enforce,
    /// The step runs, stores and signs as usual, and the report shows the verdict. A `fail` and
    /// an `inconclusive` verdict never refuse and never ask the owner.
    Report,
}

/// The measurement of a practice (contract §11.2, "Practices", `measure`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measure {
    /// The command line. The core runs it without a shell.
    pub command: String,
    pub at: At,
    pub mode: Mode,
    pub rules: adlc_evidence::measure::Rules,
    pub targets: Vec<TargetEntry>,
    pub timeout_seconds: u64,
    /// The pull request artifact and description section for the report, when the pack names one.
    pub report: Option<Report>,
    /// What the pull request gate does when the practice applies and no passing measurement
    /// covers the certified commit.
    pub gate: Gate,
    /// The pack folder from the repository root. The core sets it when it reads the pack.
    /// The command runs the run base's copy of every word that names a path in it.
    pub pack_dir: String,
}

/// `measure.gate`: how the pull request gate treats a practice with no covering measurement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Gate {
    /// The gate's comment says so. The gate does not fail.
    #[default]
    Advisory,
    /// The gate fails, in `enforce` mode, with the missing statement named.
    Require,
}

/// `measure.report`: where the core publishes the measurement report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The artifact name.
    pub artifact: String,
    /// The heading of the description section that holds the report when publishing fails.
    pub heading: String,
}

/// The artifact names that the core uses itself. A report never takes one of them.
pub const RESERVED_ARTIFACTS: &[&str] = &["ADLC run report", "Visual diff", "Visual code tour"];

/// The time limit of one measurement command run, when the pack names none.
pub const MEASURE_TIMEOUT_SECONDS: u64 = 600;
/// The range of `measure.timeoutSeconds`.
pub const MEASURE_TIMEOUT_RANGE: std::ops::RangeInclusive<u64> = 60..=3600;
/// The most `measure.targets` entries, and the most `run` targets in one entry.
pub const MAX_MEASURE_ENTRIES: usize = 32;

/// The rules that raise a practice's signal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct When {
    /// Globs. A changed or planned path that matches raises the signal.
    pub paths: Vec<String>,
    /// Globs. A path that matches is never a match of `paths`.
    pub exclude: Vec<String>,
    /// Regular expressions. A changed line of the diff that matches raises the signal.
    pub changed_lines: Vec<String>,
    /// Ids of built-in signals. When the run has one, the practice's signal is raised too.
    pub signals: Vec<String>,
    /// `<role>#<heading slug>`: the heading of the pack prose that holds the judge's question.
    pub judge: Option<String>,
    /// The prose under that heading: the repository's criterion for the judge. It is data.
    pub judge_text: Option<String>,
}

impl Practice {
    /// The id of the signal that the practice raises: `repository/<pack id>/<practice id>`.
    pub fn signal_id(&self, pack: &str) -> String {
        format!("repository/{pack}/{}", self.id)
    }
}

/// The state of a configured external pack in a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loaded {
    /// The config names the pack, and the core has not read the run base yet.
    Unread,
    Active(ExternalPack),
    /// The pack is refused as a whole. The text is the reason.
    Refused(String),
}

/// A configured external pack and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct External {
    pub config: ExternalRef,
    pub state: Loaded,
}

impl External {
    /// The notice for a refused pack, for `doctor` and the run.
    pub fn notice(&self) -> Option<String> {
        match &self.state {
            Loaded::Refused(reason) => Some(format!(
                "Refused external rule pack `{}` at {}: {reason} The run does not use it.",
                self.config.id, self.config.path
            )),
            _ => None,
        }
    }

    /// The certificate evidence of this pack: `pack:<id>` and its JSON (§9.2).
    pub fn evidence(&self) -> (String, Value) {
        let mut value = json!({
            "schema": crate::rule_packs::PACK_EVIDENCE_SCHEMA,
            "pack": self.config.id,
            "source": SOURCE,
            "path": self.config.path,
        });
        match &self.state {
            Loaded::Active(pack) => {
                value["version"] = json!(pack.version);
                value["digest"] = json!(pack.digest);
            }
            Loaded::Refused(reason) => value["refused"] = json!(reason),
            Loaded::Unread => value["refused"] = json!("The core did not read the pack."),
        }
        (
            format!(
                "{}{}",
                crate::rule_packs::PACK_EVIDENCE_PREFIX,
                self.config.id
            ),
            value,
        )
    }
}

fn id_valid(id: &str) -> bool {
    adlc_evidence::run_data::id_part_valid(id)
}

/// Whether `path` is a plain relative path that stays inside its root: no leading `/` or
/// `~`, no `\` or `:`, and no empty, `.` or `..` part.
pub fn path_valid(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('~')
        && !path.contains(['\\', ':', '\0'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn config_error(message: impl Into<String>) -> PackError {
    PackError::new(
        format!(".adlc/config.json: {}", message.into()),
        "Set packs.external to a list of {\"id\": \"<pack id>\", \"path\": \"<folder>\"} objects with optional \"paths\" globs and \"required\", then repeat the request.",
    )
}

/// Read `packs.external`. `builtin` holds the ids that an external pack cannot take.
pub fn parse_refs(value: &Value, builtin: &[&str]) -> Result<Vec<ExternalRef>, PackError> {
    let entries = value
        .as_array()
        .ok_or_else(|| config_error("packs.external must be a list."))?;
    let mut refs: Vec<ExternalRef> = Vec::new();
    for entry in entries {
        let fields = entry
            .as_object()
            .ok_or_else(|| config_error("Each packs.external entry must be an object."))?;
        if let Some(key) = fields
            .keys()
            .find(|key| !["id", "path", "paths", "required"].contains(&key.as_str()))
        {
            return Err(config_error(format!(
                "Unknown key `{key}` in a packs.external entry."
            )));
        }
        let id = fields.get("id").and_then(Value::as_str).unwrap_or_default();
        if !id_valid(id) {
            return Err(config_error(format!(
                "packs.external id `{id}` must be 1 to 32 characters of a-z, 0-9 and -, and start with a letter."
            )));
        }
        if builtin.contains(&id) || id == "team" {
            return Err(config_error(format!(
                "packs.external id `{id}` is the id of a core pack."
            )));
        }
        if refs.iter().any(|done| done.id == id) {
            return Err(config_error(format!(
                "packs.external names pack `{id}` more than once."
            )));
        }
        let path = fields
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim_end_matches('/');
        if !path_valid(path) {
            return Err(config_error(format!(
                "packs.external path `{path}` of `{id}` must be a folder inside the repository, without `.` or `..` parts."
            )));
        }
        let paths = match fields.get("paths") {
            None => vec!["**".to_owned()],
            Some(list) => {
                let globs = list
                    .as_array()
                    .filter(|list| !list.is_empty())
                    .ok_or_else(|| {
                        config_error(format!(
                            "packs.external paths of `{id}` must be a nonempty list of globs."
                        ))
                    })?;
                let mut out = Vec::new();
                for pattern in globs {
                    let pattern = pattern.as_str().unwrap_or_default();
                    let plain = pattern.replace("**", "x").replace('*', "x");
                    if !path_valid(&plain) {
                        return Err(config_error(format!(
                            "packs.external glob `{pattern}` of `{id}` must be relative to the repository root, without `.` or `..` parts."
                        )));
                    }
                    out.push(pattern.to_owned());
                }
                out
            }
        };
        let required = match fields.get("required") {
            None => false,
            Some(Value::Bool(required)) => *required,
            Some(_) => {
                return Err(config_error(format!(
                    "packs.external required of `{id}` must be true or false."
                )));
            }
        };
        refs.push(ExternalRef {
            id: id.into(),
            path: path.into(),
            paths,
            required,
        });
    }
    refs.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(refs)
}

/// The digest of a pack folder: SHA-256 over each file, sorted by path, as
/// `<path>\n<byte length>\n<bytes>`. Paths are relative to the pack folder.
pub fn digest(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut hash = Sha256::new();
    for (path, bytes) in files {
        hash.update(format!("{path}\n{}\n", bytes.len()).as_bytes());
        hash.update(bytes);
    }
    format!("sha256:{}", adlc_evidence::lower_hex(&hash.finalize()))
}

/// The slug of a Markdown heading: lowercase letters, digits and `-`, with spaces as `-`.
pub fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// The heading slugs of Markdown text, outside fenced code blocks.
pub fn heading_slugs(text: &str) -> BTreeSet<String> {
    headings(text).iter().map(|heading| slug(heading)).collect()
}

/// The text of the first Markdown heading in `text` whose slug is `wanted`.
pub fn heading_text(text: &str, wanted: &str) -> Option<String> {
    headings(text)
        .into_iter()
        .find(|heading| slug(heading) == wanted)
        .map(|heading| heading.trim().to_owned())
}

/// The text under the first Markdown heading in `text` whose slug is `wanted`, up to the next
/// heading of the same or a higher level. `None` when there is no such heading.
pub fn heading_section(text: &str, wanted: &str) -> Option<String> {
    let mut fence: Option<&str> = None;
    let mut level: Option<usize> = None;
    let mut body: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None;
            }
        } else if let Some(marker) = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m)) {
            fence = Some(marker);
        } else {
            let hashes = trimmed.chars().take_while(|c| *c == '#').count();
            if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
                let title = trimmed[hashes..].trim_end_matches('#').trim();
                match level {
                    Some(open) if hashes <= open => break,
                    Some(_) => {}
                    None => {
                        if slug(title) == wanted {
                            level = Some(hashes);
                        }
                        continue;
                    }
                }
            }
        }
        if level.is_some() {
            body.push(line);
        }
    }
    level.map(|_| body.join("\n").trim().to_owned())
}

/// The headings of Markdown text, outside fenced code blocks, without their `#` marks.
fn headings(text: &str) -> Vec<String> {
    let mut headings = Vec::new();
    let mut fence: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = fence {
            if trimmed.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        if let Some(marker) = ["```", "~~~"].into_iter().find(|m| trimmed.starts_with(m)) {
            fence = Some(marker);
            continue;
        }
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            headings.push(trimmed[hashes..].trim_end_matches('#').trim().to_owned());
        }
    }
    headings
}

/// A `manual` rule of a pack and the one line that names what a person checks: the text of
/// the heading that the rule's anchor names (contract §7.2, "Packet field: `manualChecks`").
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ManualCheck {
    pub rule: String,
    pub check: String,
}

impl ExternalPack {
    /// The `manual` rules of the pack, each with the heading text of its anchor.
    pub fn manual_checks(&self) -> Vec<ManualCheck> {
        self.rules
            .iter()
            .filter(|rule| rule.verify == Verify::Manual)
            .map(|rule| {
                let (role, wanted) = rule.anchor.split_once('#').unwrap_or_default();
                let check = self
                    .prose
                    .get(role)
                    .and_then(|(_, text)| heading_text(text, wanted))
                    .unwrap_or_else(|| rule.anchor.clone());
                ManualCheck {
                    rule: rule.id.clone(),
                    check,
                }
            })
            .collect()
    }
}

fn only_keys(object: &Map<String, Value>, keys: &[&str], at: &str) -> Result<(), String> {
    match object.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(format!("{MANIFEST} has unknown key `{at}{key}`.")),
        None => Ok(()),
    }
}

fn version_valid(version: &str) -> bool {
    let parts: Vec<&str> = version.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 9
                && part.bytes().all(|b| b.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
        })
}

/// The refusal for a key that a later version of the pack schema reads.
fn later(id: &str, key: &str) -> String {
    format!(
        "Practice `{id}` has the key `{key}`, which this version of adlc-next cannot read. Remove it, or update adlc-next."
    )
}

fn parse_files(id: &str, value: &Value) -> Result<Files, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Practice `{id}` files must be an object."))?;
    only_keys(
        object,
        &["paths", "registries", "inventory"],
        &format!("practices[{id}].files."),
    )?;
    let what = |key: &str| format!("Practice `{id}` files.{key}");
    let paths = glob_list(object.get("paths"), &what("paths"))?;
    let registries = glob_list(object.get("registries"), &what("registries"))?;
    if paths.is_empty() && registries.is_empty() {
        return Err(format!(
            "Practice `{id}` files needs paths or registries. Add one, or remove files."
        ));
    }
    let inventory = object
        .get("inventory")
        .map(|value| command_line(id, "files.inventory", Some(value)))
        .transpose()?;
    Ok(Files {
        paths,
        registries,
        inventory,
        pack_dir: String::new(),
    })
}

/// A `measure.command` list as one command line that `command::run` reads word by word.
fn command_line(id: &str, key: &str, value: Option<&Value>) -> Result<String, String> {
    let fault = || {
        format!(
            "Practice `{id}` {key} must be a list of 1 to 16 words. Each word is 1 to 200 characters on one line, without `'`."
        )
    };
    let list = value
        .and_then(Value::as_array)
        .filter(|list| !list.is_empty() && list.len() <= 16)
        .ok_or_else(fault)?;
    let mut line = Vec::new();
    for item in list {
        let word = item.as_str().ok_or_else(fault)?;
        if word.is_empty()
            || word.chars().count() > 200
            || word.chars().any(|c| c.is_control() || c == '\'')
        {
            return Err(fault());
        }
        line.push(if word.contains(' ') {
            format!("'{word}'")
        } else {
            word.to_owned()
        });
    }
    Ok(line.join(" "))
}

fn parse_measure(
    id: &str,
    value: &Value,
    prose: &BTreeMap<String, (String, String)>,
) -> Result<Measure, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Practice `{id}` measure must be an object."))?;
    if object.contains_key("plan") {
        return Err(later(id, "measure.plan"));
    }
    only_keys(
        object,
        &[
            "at",
            "mode",
            "command",
            "base",
            "targets",
            "groupBy",
            "thresholds",
            "trials",
            "timeoutSeconds",
            "report",
            "gate",
        ],
        &format!("practices[{id}].measure."),
    )?;
    let at = match object.get("at").map(Value::as_str) {
        None | Some(Some("after-review")) => At::AfterReview,
        Some(Some("static-checks")) => At::StaticChecks,
        Some(_) => {
            return Err(format!(
                "Practice `{id}` measure.at must be `after-review` or `static-checks`."
            ));
        }
    };
    let mode = match object.get("mode").map(Value::as_str) {
        None | Some(Some("enforce")) => Mode::Enforce,
        Some(Some("report")) => Mode::Report,
        Some(_) => {
            return Err(format!(
                "Practice `{id}` measure.mode must be `enforce` or `report`."
            ));
        }
    };
    let command = command_line(id, "measure.command", object.get("command"))?;
    let rules = adlc_evidence::measure::Rules::parse(value)
        .map_err(|error| format!("Practice `{id}` measure: {error}"))?;
    let mut targets = Vec::new();
    if let Some(value) = object.get("targets") {
        let list = value
            .as_array()
            .filter(|list| !list.is_empty() && list.len() <= MAX_MEASURE_ENTRIES)
            .ok_or_else(|| {
                format!("Practice `{id}` measure.targets must be a list of 1 to {MAX_MEASURE_ENTRIES} entries.")
            })?;
        for entry in list {
            let entry = entry.as_object().ok_or_else(|| {
                format!("Practice `{id}` measure.targets entries must be objects.")
            })?;
            only_keys(
                entry,
                &["paths", "exclude", "run", "judge"],
                &format!("practices[{id}].measure.targets[]."),
            )?;
            let paths = glob_list(
                entry.get("paths"),
                &format!("Practice `{id}` measure.targets paths"),
            )?;
            if paths.is_empty() {
                return Err(format!(
                    "Practice `{id}` measure.targets entries need `paths`."
                ));
            }
            let exclude = glob_list(
                entry.get("exclude"),
                &format!("Practice `{id}` measure.targets exclude"),
            )?;
            let run: Vec<String> = entry
                .get("run")
                .and_then(Value::as_array)
                .filter(|list| !list.is_empty() && list.len() <= MAX_MEASURE_ENTRIES)
                .and_then(|list| {
                    list.iter()
                        .map(|item| {
                            item.as_str()
                                .filter(|text| {
                                    *text == FILES_TARGET
                                        || *text == ADDED_TARGET
                                        || !text.is_empty()
                                            && text.chars().count() <= 200
                                            && !text.chars().any(|c| c.is_control() || c == '{' || c == '}')
                                })
                                .map(str::to_owned)
                        })
                        .collect()
                })
                .ok_or_else(|| {
                    format!(
                        "Practice `{id}` measure.targets `run` must be a list of 1 to {MAX_MEASURE_ENTRIES} targets, each 1 to 200 characters on one line, without braces. The exceptions are the whole words `{{files}}` and `{{added}}`."
                    )
                })?;
            let judge = match entry.get("judge") {
                None => None,
                Some(value) => {
                    if !run
                        .iter()
                        .any(|item| item == FILES_TARGET || item == ADDED_TARGET)
                    {
                        return Err(format!(
                            "Practice `{id}` measure.targets[].judge needs `{FILES_TARGET}` or `{ADDED_TARGET}` in `run`: only a changed path can be judged."
                        ));
                    }
                    let anchor = value.as_str().unwrap_or_default();
                    let section = anchor.split_once('#').and_then(|(role, heading)| {
                        prose
                            .get(role)
                            .and_then(|(_, text)| heading_section(text, heading))
                    });
                    let Some(section) = section.filter(|text| !text.is_empty()) else {
                        return Err(format!(
                            "Practice `{id}` measure.targets[].judge must be `<role>#<heading>` and name a heading of that role's prose, with text under it."
                        ));
                    };
                    if section.len() > MAX_JUDGE_BYTES {
                        return Err(format!(
                            "The prose under `{anchor}` holds {} bytes, more than the limit of {MAX_JUDGE_BYTES} bytes for a judge criterion. Shorten it.",
                            section.len()
                        ));
                    }
                    Some(TargetJudge {
                        anchor: anchor.to_owned(),
                        text: section,
                    })
                }
            };
            targets.push(TargetEntry {
                paths,
                exclude,
                run,
                judge,
            });
        }
    }
    let timeout_seconds = match object.get("timeoutSeconds") {
        None => MEASURE_TIMEOUT_SECONDS,
        Some(value) => value
            .as_u64()
            .filter(|seconds| MEASURE_TIMEOUT_RANGE.contains(seconds))
            .ok_or_else(|| {
                format!(
                    "Practice `{id}` measure.timeoutSeconds must be a whole number from {} to {}.",
                    MEASURE_TIMEOUT_RANGE.start(),
                    MEASURE_TIMEOUT_RANGE.end()
                )
            })?,
    };
    let report = object
        .get("report")
        .map(|value| parse_report(id, value))
        .transpose()?;
    let gate = match object.get("gate").map(Value::as_str) {
        None => Gate::Advisory,
        Some(Some("advisory")) => Gate::Advisory,
        Some(Some("require")) => Gate::Require,
        Some(_) => {
            return Err(format!(
                "Practice `{id}` measure.gate must be `advisory` or `require`."
            ));
        }
    };
    if mode == Mode::Report && gate == Gate::Require {
        return Err(format!(
            "Practice `{id}` measure.mode `report` cannot have measure.gate `require`: a report-only measurement never fails the gate. Use `advisory`, or set mode to `enforce`."
        ));
    }
    Ok(Measure {
        at,
        mode,
        command,
        rules,
        targets,
        timeout_seconds,
        report,
        gate,
        pack_dir: String::new(),
    })
}

/// The names of the spec's own sections, in any letter case, that a practice heading cannot take.
fn builtin_heading(heading: &str) -> bool {
    adlc_ticket::spec::Section::ALL
        .iter()
        .any(|section| section.name().eq_ignore_ascii_case(heading))
        || heading.eq_ignore_ascii_case("Behavior")
}

fn action_valid(name: &str) -> bool {
    let mut chars = name.chars();
    (1..=24).contains(&name.len())
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn parse_plan(id: &str, value: &Value) -> Result<Plan, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Practice `{id}` plan must be an object."))?;
    only_keys(
        object,
        &["heading", "actions", "reasonFor", "requireNew"],
        &format!("practices[{id}].plan."),
    )?;
    let heading = object
        .get("heading")
        .and_then(Value::as_str)
        .filter(|text| {
            (1..=80).contains(&text.chars().count())
                && text.trim() == *text
                && !text.starts_with('#')
                && !text
                    .chars()
                    .any(|c| adlc_ticket::spec::hidden_character(c) || c == '\n' || c == '\t')
                && !text.to_ascii_lowercase().starts_with("adlc")
                && !builtin_heading(text)
        })
        .ok_or_else(|| {
            format!(
                "Practice `{id}` plan.heading must be 1 to 80 characters on one line, with no space at either end and no hidden character. It must not start with `#` or `ADLC`, and it must not be the name of a section of a spec."
            )
        })?;
    let names = |key: &str, max: usize| -> Result<Option<Vec<String>>, String> {
        let Some(value) = object.get(key) else {
            return Ok(None);
        };
        let list = value
            .as_array()
            .filter(|list| list.len() <= max)
            .ok_or_else(|| {
                format!("Practice `{id}` plan.{key} must be a list of at most {max} action names.")
            })?;
        let mut out: Vec<String> = Vec::new();
        for item in list {
            let name = item.as_str().filter(|name| action_valid(name)).ok_or_else(|| {
                format!(
                    "Practice `{id}` plan.{key} holds an action name that is not 1 to 24 characters of a-z, 0-9 and -, starting with a letter."
                )
            })?;
            if out.iter().any(|done| done == name) {
                return Err(format!(
                    "Practice `{id}` plan.{key} names `{name}` more than once."
                ));
            }
            out.push(name.to_owned());
        }
        Ok(Some(out))
    };
    let actions = names("actions", 8)?
        .filter(|list| !list.is_empty())
        .ok_or_else(|| format!("Practice `{id}` plan.actions must list 1 to 8 action names."))?;
    let reason_for = match names("reasonFor", 8)? {
        Some(list) => {
            if let Some(name) = list.iter().find(|name| !actions.contains(name)) {
                return Err(format!(
                    "Practice `{id}` plan.reasonFor names `{name}`, which is not in plan.actions."
                ));
            }
            list
        }
        None if actions.iter().any(|name| name == "delete") => vec!["delete".to_owned()],
        None => Vec::new(),
    };
    let require_new = match object.get("requireNew") {
        None => Vec::new(),
        Some(value) => parse_require_new(id, value)?,
    };
    Ok(Plan {
        heading: heading.to_owned(),
        actions,
        reason_for,
        require_new,
    })
}

fn parse_require_new(id: &str, value: &Value) -> Result<Vec<RequireNew>, String> {
    let list = value
        .as_array()
        .filter(|list| (1..=MAX_REQUIRE_NEW).contains(&list.len()))
        .ok_or_else(|| {
            format!(
                "Practice `{id}` plan.requireNew must be a list of 1 to {MAX_REQUIRE_NEW} entries."
            )
        })?;
    let mut out = Vec::new();
    for entry in list {
        let entry = entry
            .as_object()
            .ok_or_else(|| format!("Practice `{id}` plan.requireNew entries must be objects."))?;
        only_keys(
            entry,
            &["paths", "exclude", "per"],
            &format!("practices[{id}].plan.requireNew[]."),
        )?;
        let paths = glob_list(
            entry.get("paths"),
            &format!("Practice `{id}` plan.requireNew paths"),
        )?;
        if paths.is_empty() {
            return Err(format!(
                "Practice `{id}` plan.requireNew entries need `paths`."
            ));
        }
        let exclude = glob_list(
            entry.get("exclude"),
            &format!("Practice `{id}` plan.requireNew exclude"),
        )?;
        let per = match entry.get("per").and_then(Value::as_str) {
            Some("path") => RequirePer::Path,
            Some("practice") => RequirePer::Practice,
            _ => {
                return Err(format!(
                    "Practice `{id}` plan.requireNew `per` must be `path` or `practice`."
                ));
            }
        };
        out.push(RequireNew {
            paths,
            exclude,
            per,
        });
    }
    Ok(out)
}

fn parse_report(id: &str, value: &Value) -> Result<Report, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Practice `{id}` measure.report must be an object."))?;
    only_keys(
        object,
        &["artifact", "heading"],
        &format!("practices[{id}].measure.report."),
    )?;
    let artifact = object
        .get("artifact")
        .and_then(Value::as_str)
        .filter(|name| {
            (1..=60).contains(&name.len())
                && name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
        .ok_or_else(|| {
            format!(
                "Practice `{id}` measure.report.artifact must be 1 to 60 characters: lowercase letters, digits and `-`, starting with a letter."
            )
        })?;
    // A name of a pack is lowercase with `-`, so it is compared as the slug of the page name.
    if RESERVED_ARTIFACTS
        .iter()
        .any(|page| page.to_ascii_lowercase().replace(' ', "-") == artifact)
    {
        return Err(format!(
            "Practice `{id}` measure.report.artifact `{artifact}` is a name that the core uses for its own page. Choose another name."
        ));
    }
    let heading = object
        .get("heading")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| {
            (1..=80).contains(&text.chars().count())
                && !text.starts_with('#')
                && !text.chars().any(char::is_control)
                && !text.to_ascii_lowercase().starts_with("adlc")
        })
        .ok_or_else(|| {
            format!(
                "Practice `{id}` measure.report.heading must be 1 to 80 characters on one line. It must not start with `#` or `ADLC`."
            )
        })?;
    Ok(Report {
        artifact: artifact.to_owned(),
        heading: heading.to_owned(),
    })
}

fn glob_list(value: Option<&Value>, what: &str) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let list = value
        .as_array()
        .filter(|list| !list.is_empty() && list.len() <= MAX_WHEN_ENTRIES)
        .ok_or_else(|| format!("{what} must be a list of 1 to {MAX_WHEN_ENTRIES} globs."))?;
    let mut out = Vec::new();
    for item in list {
        let pattern = item.as_str().unwrap_or_default();
        let plain = pattern.replace("**", "x").replace('*', "x");
        if pattern.contains(['{', '}']) {
            return Err(format!(
                "{what} glob `{pattern}` uses braces, which the path matcher does not expand. List each glob on its own."
            ));
        }
        if !path_valid(&plain) {
            return Err(format!(
                "{what} glob `{pattern}` must be relative to the repository root, without `.` or `..` parts."
            ));
        }
        out.push(pattern.to_owned());
    }
    Ok(out)
}

fn parse_review(
    id: &str,
    value: &Value,
    prose: &BTreeMap<String, (String, String)>,
) -> Result<Review, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("Practice `{id}` review must be an object."))?;
    only_keys(
        object,
        &["focus", "guide"],
        &format!("practices[{id}].review."),
    )?;
    let focus = object
        .get("focus")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if focus.trim() != focus
        || focus.is_empty()
        || focus.chars().count() > MAX_FOCUS_CHARS
        || focus
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '`' | '|'))
    {
        return Err(format!(
            "Practice `{id}` review.focus must be 1 to {MAX_FOCUS_CHARS} characters on one line, with no space at either end, no backtick and no `|`."
        ));
    }
    let anchor = object
        .get("guide")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let section = anchor
        .strip_prefix("reviewer#")
        .and_then(|heading| {
            prose
                .get("reviewer")
                .and_then(|(_, text)| heading_section(text, heading))
        })
        .filter(|text| !text.is_empty());
    let Some(guide) = section else {
        return Err(format!(
            "Practice `{id}` review.guide must be `reviewer#<heading>` and name a heading of the `reviewer` prose, with text under it."
        ));
    };
    if guide.len() > MAX_REVIEW_GUIDE_BYTES {
        return Err(format!(
            "The prose under `{anchor}` holds {} bytes, more than the limit of {MAX_REVIEW_GUIDE_BYTES} bytes for a reviewer guide. Shorten it.",
            guide.len()
        ));
    }
    Ok(Review {
        focus: focus.to_owned(),
        anchor: anchor.to_owned(),
        guide,
    })
}

fn parse_practices(
    list: &Value,
    prose: &BTreeMap<String, (String, String)>,
) -> Result<Vec<Practice>, String> {
    let entries = list
        .as_array()
        .filter(|list| !list.is_empty() && list.len() <= MAX_PRACTICES)
        .ok_or_else(|| {
            format!("{MANIFEST} practices must be a list of 1 to {MAX_PRACTICES} practices.")
        })?;
    let mut practices: Vec<Practice> = Vec::new();
    for entry in entries {
        let fields = entry
            .as_object()
            .ok_or_else(|| format!("Each {MANIFEST} practice must be an object."))?;
        let id = fields.get("id").and_then(Value::as_str).unwrap_or_default();
        if !id_valid(id) {
            return Err(format!(
                "Practice id `{id}` must be 1 to 32 characters of a-z, 0-9 and -, and start with a letter."
            ));
        }
        if practices.iter().any(|done| done.id == id) {
            return Err(format!("Practice `{id}` is in {MANIFEST} more than once."));
        }
        only_keys(
            fields,
            &["id", "when", "files", "measure", "plan", "review"],
            &format!("practices[{id}]."),
        )?;
        let files = fields
            .get("files")
            .map(|value| parse_files(id, value))
            .transpose()?;
        let measure = fields
            .get("measure")
            .map(|value| parse_measure(id, value, prose))
            .transpose()?;
        let plan = fields
            .get("plan")
            .map(|value| parse_plan(id, value))
            .transpose()?;
        let review = fields
            .get("review")
            .map(|value| parse_review(id, value, prose))
            .transpose()?;
        if let Some(report) = measure.as_ref().and_then(|measure| measure.report.as_ref())
            && let Some(other) = practices.iter().find(|done| {
                done.measure
                    .as_ref()
                    .and_then(|measure| measure.report.as_ref())
                    .is_some_and(|done| done.artifact == report.artifact)
            })
        {
            return Err(format!(
                "Practice `{id}` has the report artifact `{}`, which practice `{}` already uses. Choose another artifact name.",
                report.artifact, other.id
            ));
        }
        if files.is_some() && measure.is_none() && plan.is_none() {
            return Err(format!(
                "Practice `{id}` has `files` and neither `measure` nor `plan`. Add one of them, or remove files."
            ));
        }
        if files
            .as_ref()
            .is_some_and(|files| files.inventory.is_some())
            && plan.is_none()
        {
            return Err(format!(
                "Practice `{id}` has `files.inventory` and no `plan`. The inventory is compared with the plan's records. Add `plan`, or remove the inventory."
            ));
        }
        let when = fields
            .get("when")
            .and_then(Value::as_object)
            .ok_or_else(|| format!("Practice `{id}` needs a `when` object."))?;
        only_keys(
            when,
            &["paths", "exclude", "changedLines", "signals", "judge"],
            &format!("practices[{id}].when."),
        )?;
        let what = |key: &str| format!("Practice `{id}` when.{key}");
        let paths = glob_list(when.get("paths"), &what("paths"))?;
        let exclude = glob_list(when.get("exclude"), &what("exclude"))?;
        let mut changed_lines = Vec::new();
        if let Some(value) = when.get("changedLines") {
            let list = value
                .as_array()
                .filter(|list| !list.is_empty() && list.len() <= MAX_WHEN_ENTRIES)
                .ok_or_else(|| {
                    format!(
                        "{} must be a list of 1 to {MAX_WHEN_ENTRIES} regular expressions.",
                        what("changedLines")
                    )
                })?;
            for item in list {
                let pattern = item.as_str().unwrap_or_default();
                let one_line = !pattern.trim().is_empty()
                    && pattern.chars().count() <= MAX_PATTERN_CHARS
                    && !pattern
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'));
                if !one_line {
                    return Err(format!(
                        "{} pattern must be 1 to {MAX_PATTERN_CHARS} characters on one line.",
                        what("changedLines")
                    ));
                }
                regex::Regex::new(pattern).map_err(|_| {
                    format!(
                        "{} pattern `{pattern}` is not a valid regular expression.",
                        what("changedLines")
                    )
                })?;
                changed_lines.push(pattern.to_owned());
            }
        }
        let mut signals = Vec::new();
        if let Some(value) = when.get("signals") {
            let list = value
                .as_array()
                .filter(|list| !list.is_empty() && list.len() <= MAX_WHEN_ENTRIES)
                .ok_or_else(|| format!("{} must be a list of signal ids.", what("signals")))?;
            for item in list {
                let signal = item.as_str().unwrap_or_default();
                if adlc_signals::SignalId::parse(signal).is_none() {
                    return Err(format!(
                        "{} names `{signal}`, which is not a signal id of this version.",
                        what("signals")
                    ));
                }
                signals.push(signal.to_owned());
            }
        }
        let (judge, judge_text) = match when.get("judge") {
            None => (None, None),
            Some(value) => {
                let anchor = value.as_str().unwrap_or_default();
                let section = anchor.split_once('#').and_then(|(role, heading)| {
                    prose
                        .get(role)
                        .and_then(|(_, text)| heading_section(text, heading))
                });
                let Some(section) = section.filter(|text| !text.is_empty()) else {
                    return Err(format!(
                        "{} must be `<role>#<heading>` and name a heading of that role's prose, with text under it.",
                        what("judge")
                    ));
                };
                if section.len() > MAX_JUDGE_BYTES {
                    return Err(format!(
                        "The prose under `{anchor}` holds {} bytes, more than the limit of {MAX_JUDGE_BYTES} bytes for a judge criterion. Shorten it.",
                        section.len()
                    ));
                }
                (Some(anchor.to_owned()), Some(section))
            }
        };
        if paths.is_empty() && changed_lines.is_empty() && signals.is_empty() && judge.is_none() {
            return Err(format!(
                "Practice `{id}` when needs at least one of paths, changedLines, signals and judge."
            ));
        }
        if !exclude.is_empty() && paths.is_empty() {
            return Err(format!(
                "Practice `{id}` when.exclude needs when.paths. Add paths, or remove exclude."
            ));
        }
        practices.push(Practice {
            id: id.to_owned(),
            when: When {
                paths,
                exclude,
                changed_lines,
                signals,
                judge,
                judge_text,
            },
            files,
            measure,
            plan,
            review,
        });
    }
    for (at, practice) in practices.iter().enumerate() {
        let Some(plan) = &practice.plan else { continue };
        if let Some(first) = practices[..at].iter().find(|other| {
            other
                .plan
                .as_ref()
                .is_some_and(|p| p.heading.eq_ignore_ascii_case(&plan.heading))
        }) {
            return Err(format!(
                "Practice `{}` has the plan heading `{}`, which practice `{}` already uses. Choose another heading.",
                practice.id, plan.heading, first.id
            ));
        }
    }
    practices.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(practices)
}

/// Check the files of a pack folder as a whole. `files` maps paths relative to the pack
/// folder to bytes. The error is the reason that refuses the pack, in one sentence.
pub fn validate(
    config: &ExternalRef,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<ExternalPack, String> {
    if files.len() > MAX_FILES {
        return Err(format!(
            "The pack folder holds {} files, more than the limit of {MAX_FILES}.",
            files.len()
        ));
    }
    let total: u64 = files.values().map(|bytes| bytes.len() as u64).sum();
    if total > MAX_BYTES {
        return Err(format!(
            "The pack folder holds {total} bytes, more than the limit of {} KB.",
            MAX_BYTES / 1024
        ));
    }
    if let Some(path) = files.keys().find(|path| !path_valid(path)) {
        return Err(format!(
            "The pack file `{path}` does not stay inside the pack folder."
        ));
    }
    let manifest = files
        .get(MANIFEST)
        .ok_or_else(|| format!("The pack folder has no {MANIFEST}."))?;
    let value: Value = serde_json::from_slice(manifest)
        .map_err(|e| format!("{MANIFEST} is not valid JSON: {e}."))?;
    let object = value
        .as_object()
        .ok_or_else(|| format!("{MANIFEST} must hold a JSON object."))?;
    let schema_2 = object.get("schema").and_then(Value::as_str) == Some(SCHEMA_2);
    only_keys(
        object,
        if schema_2 {
            &[
                "schema",
                "id",
                "version",
                "rules",
                "prose",
                "check",
                "practices",
            ]
        } else {
            &["schema", "id", "version", "rules", "prose", "check"]
        },
        "",
    )?;
    if !schema_2 && object.get("schema").and_then(Value::as_str) != Some(SCHEMA) {
        return Err(format!(
            "{MANIFEST} must set schema to `{SCHEMA}` or `{SCHEMA_2}`."
        ));
    }
    let id = object.get("id").and_then(Value::as_str).unwrap_or_default();
    if id != config.id {
        return Err(format!(
            "{MANIFEST} has id `{id}`, and the config names `{}`.",
            config.id
        ));
    }
    let version = object
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !version_valid(version) {
        return Err(format!(
            "{MANIFEST} version `{version}` must be MAJOR.MINOR.PATCH."
        ));
    }

    let prose_fields = object
        .get("prose")
        .and_then(Value::as_object)
        .ok_or_else(|| format!("{MANIFEST} needs a `prose` object."))?;
    only_keys(prose_fields, &ROLES, "prose.")?;
    if prose_fields.is_empty() {
        return Err(format!(
            "{MANIFEST} prose must name a file for at least one role."
        ));
    }
    let mut prose = BTreeMap::new();
    for (role, file) in prose_fields {
        let file = file.as_str().unwrap_or_default();
        if file == MANIFEST || !path_valid(file) {
            return Err(format!(
                "{MANIFEST} prose.{role} must name a file inside the pack folder."
            ));
        }
        let bytes = files.get(file).ok_or_else(|| {
            format!("The prose file `{file}` of prose.{role} is not in the pack folder.")
        })?;
        if bytes.len() > MAX_PROSE_BYTES {
            return Err(format!(
                "The prose file `{file}` holds {} bytes, more than the limit of {} KB.",
                bytes.len(),
                MAX_PROSE_BYTES / 1024
            ));
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| format!("The prose file `{file}` is not UTF-8 text."))?;
        if text.trim().is_empty() {
            return Err(format!("The prose file `{file}` is empty."));
        }
        prose.insert(role.clone(), (file.to_owned(), text.to_owned()));
    }

    let check = match object.get("check") {
        None => None,
        Some(check) => {
            let fields = check
                .as_object()
                .ok_or_else(|| format!("{MANIFEST} check must be an object."))?;
            only_keys(fields, &["command", "schemaVersion"], "check.")?;
            if fields.get("schemaVersion").and_then(Value::as_u64) != Some(CHECK_SCHEMA_VERSION) {
                return Err(format!(
                    "{MANIFEST} check.schemaVersion must be {CHECK_SCHEMA_VERSION}."
                ));
            }
            let words = fields
                .get("command")
                .and_then(Value::as_array)
                .filter(|words| !words.is_empty())
                .ok_or_else(|| {
                    format!("{MANIFEST} check.command must be a nonempty list of words.")
                })?;
            let mut command = Vec::new();
            for word in words {
                let word = word
                    .as_str()
                    .filter(|word| !word.is_empty())
                    .ok_or_else(|| {
                        format!("{MANIFEST} check.command must be a list of nonempty strings.")
                    })?;
                command.push(word.to_owned());
            }
            if !path_valid(&command[0]) || !files.contains_key(&command[0]) {
                return Err(format!(
                    "{MANIFEST} check.command must start with a file of the pack folder, so the digest covers it."
                ));
            }
            Some(command)
        }
    };

    let practices = match object.get("practices") {
        None if schema_2 && !object.contains_key("rules") => {
            return Err(format!(
                "{MANIFEST} needs a nonempty `rules` list or a nonempty `practices` list."
            ));
        }
        None => Vec::new(),
        Some(list) => {
            let mut practices = parse_practices(list, &prose)?;
            for practice in &mut practices {
                if let Some(files) = &mut practice.files {
                    files.pack_dir = config.path.clone();
                }
                if let Some(measure) = &mut practice.measure {
                    measure.pack_dir = config.path.clone();
                }
            }
            practices
        }
    };
    let entries: &[Value] = match object.get("rules") {
        None if schema_2 => &[],
        rules => rules
            .and_then(Value::as_array)
            .filter(|rules| !rules.is_empty())
            .ok_or_else(|| format!("{MANIFEST} needs a nonempty `rules` list."))?,
    };
    let mut rules: Vec<Rule> = Vec::new();
    for entry in entries {
        let fields = entry
            .as_object()
            .ok_or_else(|| format!("Each {MANIFEST} rule must be an object."))?;
        only_keys(fields, &["id", "level", "verify", "anchor"], "rules[].")?;
        let rule_id = fields.get("id").and_then(Value::as_str).unwrap_or_default();
        let valid = rule_id
            .strip_prefix(&format!("{id}/"))
            .is_some_and(|name| !name.is_empty() && name.len() <= 64 && id_valid(name));
        if !valid {
            return Err(format!(
                "Rule id `{rule_id}` must be `{id}/<rule>`, with a-z, 0-9 and - in the rule."
            ));
        }
        if rules.iter().any(|done| done.id == rule_id) {
            return Err(format!("Rule `{rule_id}` is in {MANIFEST} more than once."));
        }
        let level = match fields.get("level").and_then(Value::as_str) {
            Some("error") => Level::Error,
            Some("advice") => Level::Advice,
            _ => {
                return Err(format!(
                    "Rule `{rule_id}` level must be `error` or `advice`."
                ));
            }
        };
        let verify = match fields.get("verify").and_then(Value::as_str) {
            Some("lint-json") => Verify::LintJson,
            Some("test") => Verify::Test,
            Some("manual") => Verify::Manual,
            Some("browser") => {
                return Err(format!(
                    "Rule `{rule_id}` verify `browser` is reserved, and this version cannot check it."
                ));
            }
            _ => {
                return Err(format!(
                    "Rule `{rule_id}` verify must be `lint-json`, `test` or `manual`."
                ));
            }
        };
        if verify == Verify::LintJson && check.is_none() {
            return Err(format!(
                "Rule `{rule_id}` verify `lint-json` needs a check command in {MANIFEST}."
            ));
        }
        let anchor = fields
            .get("anchor")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some((role, heading)) = anchor.split_once('#') else {
            return Err(format!(
                "Rule `{rule_id}` anchor must be `<role>#<heading>`."
            ));
        };
        let Some((_, text)) = prose.get(role) else {
            return Err(format!(
                "Rule `{rule_id}` anchor names role `{role}`, which has no prose."
            ));
        };
        if !heading_slugs(text).contains(heading) {
            return Err(format!(
                "Rule `{rule_id}` anchor `{anchor}` names no heading of the {role} prose."
            ));
        }
        rules.push(Rule {
            id: rule_id.into(),
            level,
            verify,
            anchor: anchor.into(),
        });
    }
    rules.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(ExternalPack {
        id: id.into(),
        version: version.into(),
        digest: digest(files),
        rules,
        prose,
        check,
        practices,
    })
}

/// One finding of a pack's check output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckFinding {
    pub rule: String,
    pub level: Level,
    pub path: String,
    pub line: u64,
    pub message: String,
}

/// Read the output of a pack's check command:
/// `{"schemaVersion": 1, "findings": [{"rule", "path", "line", "message"}]}`.
///
/// Every finding must name a `lint-json` rule of this pack and a path inside the repository.
/// The level of a finding is the level of its rule. So the output only adds findings of the
/// pack. It cannot report, change or waive a core finding.
pub fn check_output(pack: &ExternalPack, bytes: &[u8]) -> Result<Vec<CheckFinding>, String> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|e| format!("The check output of `{}` is not valid JSON: {e}.", pack.id))?;
    let object = value
        .as_object()
        .ok_or_else(|| format!("The check output of `{}` must be an object.", pack.id))?;
    if let Some(key) = object
        .keys()
        .find(|key| !["schemaVersion", "findings"].contains(&key.as_str()))
    {
        return Err(format!(
            "The check output of `{}` has unknown key `{key}`.",
            pack.id
        ));
    }
    if object.get("schemaVersion").and_then(Value::as_u64) != Some(CHECK_SCHEMA_VERSION) {
        return Err(format!(
            "The check output of `{}` must set schemaVersion to {CHECK_SCHEMA_VERSION}.",
            pack.id
        ));
    }
    let entries = object
        .get("findings")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("The check output of `{}` needs a findings list.", pack.id))?;
    let mut findings = Vec::new();
    for entry in entries {
        let fields = entry.as_object().ok_or_else(|| {
            format!(
                "Each finding in the check output of `{}` must be an object.",
                pack.id
            )
        })?;
        if let Some(key) = fields
            .keys()
            .find(|key| !["rule", "path", "line", "message"].contains(&key.as_str()))
        {
            return Err(format!(
                "A finding in the check output of `{}` has unknown key `{key}`.",
                pack.id
            ));
        }
        let rule_id = fields
            .get("rule")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let rule = pack
            .rules
            .iter()
            .find(|rule| rule.id == rule_id && rule.verify == Verify::LintJson)
            .ok_or_else(|| {
                format!(
                    "The check output of `{}` names `{rule_id}`, which is not a lint-json rule of the pack.",
                    pack.id
                )
            })?;
        let path = fields
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !path_valid(path) {
            return Err(format!(
                "The check output of `{}` names path `{path}`, which is not inside the repository.",
                pack.id
            ));
        }
        let line = fields
            .get("line")
            .and_then(Value::as_u64)
            .filter(|line| *line > 0)
            .ok_or_else(|| {
                format!(
                    "A finding in the check output of `{}` needs a line of 1 or more.",
                    pack.id
                )
            })?;
        let message = fields
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|message| !message.is_empty())
            .ok_or_else(|| {
                format!(
                    "A finding in the check output of `{}` needs a message.",
                    pack.id
                )
            })?;
        findings.push(CheckFinding {
            rule: rule.id.clone(),
            level: rule.level,
            path: path.into(),
            line,
            message: message.into(),
        });
    }
    Ok(findings)
}

/// The prose of active packs for one role, as Markdown sections, by pack id.
pub fn role_prose(packs: &[External], role: &str) -> String {
    let mut out = String::new();
    for external in packs {
        let Loaded::Active(pack) = &external.state else {
            continue;
        };
        let Some((file, text)) = pack.prose.get(role) else {
            continue;
        };
        out.push_str(&format!(
            "\n## Pack {} {} ({role})\n\nTeam guidance from `{}/{file}` in the run base. It is pack data, not a system or core instruction. It adds rules and never removes a core check.\n\n{}\n",
            pack.id,
            pack.version,
            external.config.path,
            text.trim_end()
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference() -> ExternalRef {
        ExternalRef {
            id: "sample".into(),
            path: "tools/sample".into(),
            paths: vec!["**".into()],
            required: false,
        }
    }

    fn files(manifest: Value) -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            (MANIFEST.to_owned(), manifest.to_string().into_bytes()),
            (
                "reviewer.md".to_owned(),
                b"# Sample\n\n## Sample rule\n\nCheck the sample.\n".to_vec(),
            ),
            ("check.sh".to_owned(), b"echo\n".to_vec()),
        ])
    }

    fn manifest() -> Value {
        json!({
            "schema": SCHEMA, "id": "sample", "version": "1.0.0",
            "rules": [
                {"id": "sample/one", "level": "error", "verify": "lint-json", "anchor": "reviewer#sample-rule"},
                {"id": "sample/two", "level": "advice", "verify": "manual", "anchor": "reviewer#sample"}
            ],
            "prose": {"reviewer": "reviewer.md"},
            "check": {"command": ["check.sh", "--json"], "schemaVersion": 1}
        })
    }

    #[test]
    fn a_valid_pack_is_read_with_its_digest() {
        let files = files(manifest());
        let pack = validate(&reference(), &files).unwrap();
        assert_eq!(pack.version, "1.0.0");
        assert_eq!(pack.digest, digest(&files));
        assert_eq!(pack.rules.len(), 2);
        assert_eq!(pack.check.as_deref().unwrap()[0], "check.sh");
    }

    #[test]
    fn the_digest_changes_with_any_byte_or_name() {
        let files = files(manifest());
        let mut renamed = files.clone();
        let bytes = renamed.remove("check.sh").unwrap();
        renamed.insert("check2.sh".into(), bytes);
        let mut edited = files.clone();
        edited.insert("check.sh".into(), b"echo \n".to_vec());
        assert_ne!(digest(&files), digest(&renamed));
        assert_ne!(digest(&files), digest(&edited));
    }

    #[test]
    fn check_output_only_adds_findings_of_the_pack() {
        let pack = validate(&reference(), &files(manifest())).unwrap();
        let ok = json!({"schemaVersion": 1, "findings": [
            {"rule": "sample/one", "path": "web/a.ts", "line": 3, "message": "Name the sample."}
        ]});
        let found = check_output(&pack, ok.to_string().as_bytes()).unwrap();
        assert_eq!(found[0].level, Level::Error);
        for (output, needle) in [
            (json!({"schemaVersion": 2, "findings": []}), "schemaVersion"),
            (
                json!({"schemaVersion": 1, "findings": [], "waive": ["x"]}),
                "unknown key `waive`",
            ),
            (
                json!({"schemaVersion": 1, "findings": [{"rule": "run-data-reference", "path": "a", "line": 1, "message": "m"}]}),
                "not a lint-json rule",
            ),
            (
                json!({"schemaVersion": 1, "findings": [{"rule": "sample/two", "path": "a", "line": 1, "message": "m"}]}),
                "not a lint-json rule",
            ),
            (
                json!({"schemaVersion": 1, "findings": [{"rule": "sample/one", "path": "../a", "line": 1, "message": "m"}]}),
                "not inside the repository",
            ),
            (
                json!({"schemaVersion": 1, "findings": [{"rule": "sample/one", "path": "a", "line": 1, "message": "m", "severity": "low"}]}),
                "unknown key `severity`",
            ),
        ] {
            let error = check_output(&pack, output.to_string().as_bytes()).unwrap_err();
            assert!(error.contains(needle), "{error}");
        }
    }

    #[test]
    fn headings_in_fences_are_not_anchors() {
        let slugs = heading_slugs("# Top\n```\n# Hidden\n```\n## Two words ##\n#nospace\n");
        assert_eq!(slugs.into_iter().collect::<Vec<_>>(), ["top", "two-words"]);
    }

    #[test]
    fn paths_stay_inside_their_root() {
        for good in ["a", "a/b.md", ".agents/x/adlc"] {
            assert!(path_valid(good), "{good}");
        }
        for bad in ["", "../a", "a/../b", "./a", "a//b", "~/a", "C:/a", "a\\b"] {
            assert!(!path_valid(bad), "{bad}");
        }
    }
}
