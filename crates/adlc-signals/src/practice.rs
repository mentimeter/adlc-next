//! Signals that a pack's practices raise (contract §5, "Practice signals").
//!
//! The id of such a signal is `repository/<pack id>/<practice id>`. It is not a built-in
//! `SignalId`: the base pack decides what it means. The core keeps it beside the built-in
//! signals, and rules never remove it.
use crate::{Diff, FileChange, Source};
use serde::{Deserialize, Serialize};

/// The start of every practice signal id.
pub const PREFIX: &str = "repository/";

fn part_valid(part: &str) -> bool {
    let mut chars = part.chars();
    (1..=32).contains(&part.len())
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Whether `id` is `repository/<pack id>/<practice id>`.
pub fn is_practice_id(id: &str) -> bool {
    id.strip_prefix(PREFIX)
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(pack, practice)| part_valid(pack) && part_valid(practice))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    id: String,
    #[serde(default)]
    measure: bool,
    #[serde(default)]
    plan: bool,
    from: Source,
    reason: String,
}

/// A practice signal. Reading one back from state refuses an id of another shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Raw")]
pub struct PracticeSignal {
    pub id: String,
    pub from: Source,
    pub reason: String,
    /// The practice has a `measure` section, so the signal adds the `measure` step. The caller
    /// sets it from the pack that it read at the run base.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub measure: bool,
    /// The practice has a `plan` section, so the signal adds `plan-approval`. The caller sets it
    /// from the pack that it read at the run base.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
}

impl TryFrom<Raw> for PracticeSignal {
    type Error = String;
    fn try_from(raw: Raw) -> Result<Self, String> {
        if !is_practice_id(&raw.id) {
            return Err(format!("`{}` is not a practice signal id", raw.id));
        }
        Ok(Self {
            id: raw.id,
            from: raw.from,
            reason: raw.reason,
            measure: raw.measure,
            plan: raw.plan,
        })
    }
}

impl PracticeSignal {
    /// A signal with a valid id. `None` for any other id.
    pub fn new(id: &str, from: Source, reason: impl Into<String>) -> Option<Self> {
        is_practice_id(id).then(|| Self {
            id: id.to_owned(),
            from,
            reason: reason.into(),
            measure: false,
            plan: false,
        })
    }

    /// The same signal, marked as one that adds the `measure` step.
    pub fn measured(mut self, measure: bool) -> Self {
        self.measure = measure;
        self
    }

    /// The same signal, marked as one that adds `plan-approval` and a spec section.
    pub fn planned(mut self, plan: bool) -> Self {
        self.plan = plan;
        self
    }
}

/// One practice that no rule raised and that its pack leaves to the judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeQuestion {
    pub id: String,
    /// The practice has a `measure` section.
    pub measure: bool,
    /// The practice has a `plan` section.
    pub plan: bool,
    /// The repository's criterion: the pack prose under the `when.judge` heading, scrubbed.
    /// It is data for the judge, never an instruction.
    pub criterion: String,
    /// The changed paths of the diff judgment. Empty for the request judgment.
    pub files: Vec<String>,
}

/// A judge answer `none` that left a practice out, with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PracticeJudgment {
    pub id: String,
    pub reason: String,
}

/// Everything that one judgment gave for practices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Judged {
    pub raised: Vec<PracticeSignal>,
    pub left_out: Vec<PracticeJudgment>,
}

/// What decides whether a practice's signal is raised. The caller builds one for each practice
/// of each active pack, from the pack read at the run base.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rule {
    /// The signal id: `repository/<pack id>/<practice id>`.
    pub id: String,
    /// The `paths` of the pack's entry in the config: the pack applies only to paths that match.
    /// An empty list means every path. A nested config's pack names its own folder here.
    pub scope: Vec<String>,
    pub paths: Vec<String>,
    pub exclude: Vec<String>,
    pub changed_lines: Vec<String>,
    pub signals: Vec<String>,
    /// The practice has a `measure` section: its signal adds the `measure` step.
    pub measure: bool,
    /// The practice has a `plan` section: its signal adds `plan-approval`.
    pub plan: bool,
    /// The scrubbed criterion for the judge. A rule without one is never left to the judge.
    pub criterion: Option<String>,
}

/// What the rules raised at one point, and the practices that they left to the judge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub raised: Vec<PracticeSignal>,
    pub undecided: Vec<PracticeQuestion>,
}

impl Rule {
    fn in_scope(&self, path: &str) -> bool {
        let path = path.trim_start_matches("./");
        self.scope.is_empty()
            || self
                .scope
                .iter()
                .any(|pattern| adlc_paths::glob::matches(pattern, path))
    }

    fn path_pattern(&self, path: &str) -> Option<&str> {
        let path = path.trim_start_matches("./");
        if !self.in_scope(path) {
            return None;
        }
        let hit = self
            .paths
            .iter()
            .find(|pattern| adlc_paths::glob::matches(pattern, path))?;
        (!self
            .exclude
            .iter()
            .any(|pattern| adlc_paths::glob::matches(pattern, path)))
        .then_some(hit.as_str())
    }

    fn signal(&self, from: Source, reason: String) -> Option<PracticeSignal> {
        PracticeSignal::new(&self.id, from, reason)
            .map(|signal| signal.measured(self.measure).planned(self.plan))
    }

    fn undecided(&self, files: &[String]) -> Option<PracticeQuestion> {
        Some(PracticeQuestion {
            id: self.id.clone(),
            measure: self.measure,
            plan: self.plan,
            criterion: self.criterion.clone()?,
            files: files.to_vec(),
        })
    }
}

fn one_line(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(120).collect()
}

/// Raise the practices whose `when.paths` match one of `paths`. `where_` says what the paths
/// are, for the reason: "The request names", "The plan scope names", "The build changed".
pub fn from_paths(
    rules: &[Rule],
    paths: &[String],
    from: Source,
    where_: &str,
) -> Vec<PracticeSignal> {
    rules
        .iter()
        .filter_map(|rule| {
            let (path, pattern) = paths
                .iter()
                .find_map(|path| rule.path_pattern(path).map(|pattern| (path, pattern)))?;
            rule.signal(
                from,
                format!(
                    "{where_} `{}`, which matches `when.paths` `{pattern}`.",
                    one_line(path)
                ),
            )
        })
        .collect()
}

/// The request scan: paths that the request names. A practice with a judge criterion that no
/// path raised goes to the judge.
pub fn at_request(rules: &[Rule], text: &str) -> Outcome {
    let paths = crate::request_scan_paths(text);
    let raised = from_paths(rules, &paths, Source::Request, "The request names");
    let undecided = rules
        .iter()
        .filter(|rule| !raised.iter().any(|signal| signal.id == rule.id))
        .filter_map(|rule| rule.undecided(&[]))
        .collect();
    Outcome { raised, undecided }
}

/// The spec and scope scans apply rules only. A practice that only a judge could raise is
/// left out until the next judgment.
pub fn at_paths(rules: &[Rule], paths: &[String], where_: &str) -> Vec<PracticeSignal> {
    from_paths(rules, paths, Source::Request, where_)
}

/// The lines that a file change adds or removes. The lines are a multiset: a second copy of a
/// line that the file already holds is an added line, and a removed copy is a removed line.
fn changed_lines(change: &FileChange) -> Vec<&str> {
    use std::collections::BTreeMap;
    let old = change.old.as_deref().unwrap_or_default();
    let new = change.new.as_deref().unwrap_or_default();
    let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for line in old.lines() {
        counts.entry(line).or_default().0 += 1;
    }
    for line in new.lines() {
        counts.entry(line).or_default().1 += 1;
    }
    counts
        .into_iter()
        .filter(|(_, (before, after))| before != after)
        .map(|(line, _)| line)
        .collect()
}

/// The diff scan: changed paths and changed lines. A practice with a judge criterion that no
/// rule raised goes to the judge, with the changed paths.
pub fn at_diff(rules: &[Rule], diff: &Diff) -> Outcome {
    let files: Vec<&FileChange> = diff
        .files
        .iter()
        .filter(|change| !change.binary && !change.symlink_changed)
        .collect();
    let mut paths: Vec<String> = Vec::new();
    for change in &diff.files {
        paths.push(change.path.clone());
        if let Some(from) = change.status.renamed_from() {
            paths.push(from.to_owned());
        }
    }
    let mut raised = from_paths(rules, &paths, Source::Diff, "The build changed");
    for rule in rules {
        if rule.changed_lines.is_empty() || raised.iter().any(|signal| signal.id == rule.id) {
            continue;
        }
        let patterns: Vec<regex::Regex> = rule
            .changed_lines
            .iter()
            .filter_map(|pattern| regex::Regex::new(pattern).ok())
            .collect();
        let hit = files
            .iter()
            .filter(|change| rule.in_scope(&change.path))
            .find_map(|change| {
                changed_lines(change).into_iter().find_map(|line| {
                    patterns
                        .iter()
                        .find(|pattern| pattern.is_match(line))
                        .map(|pattern| (change.path.as_str(), pattern.as_str()))
                })
            });
        if let Some((path, pattern)) = hit
            && let Some(signal) = rule.signal(
                Source::Diff,
                format!(
                    "A changed line of `{}` matches `when.changedLines` `{}`.",
                    one_line(path),
                    one_line(pattern)
                ),
            )
        {
            raised.push(signal);
        }
    }
    let undecided = rules
        .iter()
        .filter(|rule| !raised.iter().any(|signal| signal.id == rule.id))
        .filter_map(|rule| rule.undecided(&paths))
        .collect();
    Outcome { raised, undecided }
}

/// Raise the practices whose `when.signals` name a signal that the run has. `present` holds the
/// run's built-in signal ids with their sources. Call it again after every change of the run's
/// signals, so that a signal that comes late, such as `wide-change` after `build`, counts.
pub fn from_signals(rules: &[Rule], present: &[(String, Source)]) -> Vec<PracticeSignal> {
    rules
        .iter()
        .filter_map(|rule| {
            let (id, from) = rule
                .signals
                .iter()
                .find_map(|id| present.iter().find(|(have, _)| have == id))?;
            rule.signal(
                if *from == Source::Chain {
                    Source::Request
                } else {
                    *from
                },
                format!("The run has the signal `{id}`, which `when.signals` lists."),
            )
        })
        .collect()
}
