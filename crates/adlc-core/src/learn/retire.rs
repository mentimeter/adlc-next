//! `learn propose --retire`: propose to retire learnings that no longer earn their keep
//! (contract §7.1, "Retire learnings").
//!
//! A learning is retired when its text is gone, when a person edited it, when the code it
//! points at is gone (rot), or when its cluster has not recurred for many runs (decay). The
//! proposal is one pull request that a person reviews. It only removes the learning's own
//! lines and probe files, and it appends one `retired` line to the ledger for each learning.
//! A dry run, the default, writes nothing. A learning of a security-floor reviewer is never
//! retired.

use super::learned::{Tracked, recurs_for};
use super::propose::{
    self, ANY_SCOPE, Candidate, Draft, Form, Host, LEDGER_PATH, Learning, LedgerWindow,
    MAX_BODY_BYTES, MAX_LEARNINGS, learning_id, plural,
};
use super::sanitize::{self, Profile, SECTION_END, SECTION_START};
use super::{RunInput, Window, gather};
use crate::refusal::Refusal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The schema of a `retired` ledger line.
pub const RETIRED_SCHEMA: &str = "adlc.learning-retired/1";
/// The branch prefix of a retire pull request. It starts with the learn prefix, so the rule of
/// one open learn pull request covers it.
pub const RETIRE_BRANCH_PREFIX: &str = "adlc-learn/retire-";
/// The root config that holds `learn.retire`.
pub const ROOT_CONFIG: &str = ".adlc/config.json";
/// Defaults and bounds of `learn.retire.quietRuns`.
pub const DEFAULT_QUIET_RUNS: usize = 50;
pub const MIN_QUIET_RUNS: usize = 10;
pub const MAX_QUIET_RUNS: usize = 1000;
/// Defaults and bounds of `learn.retire.days`.
pub const DEFAULT_DAYS: u64 = 90;
pub const MIN_DAYS: u64 = 30;
pub const MAX_DAYS: u64 = 3650;
/// The most runs that the decay window reads.
pub const MAX_WINDOW_RUNS: usize = 2000;
/// The probe files of a learned rule.
pub const PROBE_FILES: &[&str] = &["probe.json", "trips.diff", "clean.diff"];

/// Why a learning is retired. The order is the order in a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// The learning's section or line is gone from its target.
    TargetGone,
    /// The text is still there, but the code of the folders it names is gone.
    Rot,
    /// A person edited the text, so it no longer matches its template.
    TargetEdited,
    /// The cluster has not recurred in the newest `quietRuns` runs that held the learning.
    Decayed,
}

impl Reason {
    /// The code in a reply and a ledger line.
    pub fn code(self) -> &'static str {
        match self {
            Self::TargetGone => "target-gone",
            Self::Rot => "rot",
            Self::TargetEdited => "target-edited",
            Self::Decayed => "decayed",
        }
    }

    /// Whether the pull request removes the learning's text and probes. Edited text belongs to
    /// a person, so the core never removes it; the ledger only stops tracking it.
    pub fn removes(self) -> bool {
        self != Self::TargetEdited
    }

    fn explain(self) -> &'static str {
        match self {
            Self::TargetGone => {
                "The section or line of the learning is gone from its target file. The pull request removes the probe files that are left."
            }
            Self::Rot => {
                "The text is still there, but the folders that it names hold no code on the base. The pull request removes the text and its probe files."
            }
            Self::TargetEdited => {
                "A person edited the text, so it no longer matches its template. The pull request keeps the text and only stops tracking it in the ledger."
            }
            Self::Decayed => {
                "The cluster did not recur in the newest runs that held the learning. The pull request removes the text and its probe files."
            }
        }
    }
}

/// One `retired` line of `learnings/ledger.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Retired {
    pub schema: String,
    pub id: String,
    pub fingerprint: String,
    pub reason: Reason,
    /// Runs of the decay window whose certified commit held the learning.
    pub held_runs: usize,
    /// The newest of those runs in which the cluster did not recur, in a row.
    pub quiet_runs: usize,
    pub window: LedgerWindow,
    pub input_digest: String,
}

fn hex(text: &str, lengths: &[usize]) -> bool {
    lengths.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Retired {
    /// The reason the line breaks the schema, or `None` when it is valid. A line must also
    /// name an earlier learning of the ledger; [`parse_ledger`] checks that.
    pub fn problem(&self) -> Option<&'static str> {
        if self.schema != RETIRED_SCHEMA {
            return Some("schema");
        }
        let fingerprint_ok = self
            .fingerprint
            .strip_prefix("fp:")
            .is_some_and(|digits| hex(digits, &[16]));
        if !fingerprint_ok {
            return Some("fingerprint");
        }
        if self.id != learning_id(&self.fingerprint) {
            return Some("id");
        }
        if self.quiet_runs > self.held_runs
            || (self.reason == Reason::Decayed && self.quiet_runs == 0)
        {
            return Some("runs");
        }
        if self.window.days == 0
            || self.window.runs == 0
            || !adlc_evidence::object_id(&self.window.base)
        {
            return Some("window");
        }
        if !super::verify::digest_ok(&self.input_digest) {
            return Some("inputDigest");
        }
        None
    }
}

/// The checked ledger: every learning line and every `retired` line, in ledger order.
///
/// Activity is positional. A `retired` line retires the learning lines before it. A learning
/// line after it, which a person adds by hand, makes the learning active again.
#[derive(Clone, Debug, Default)]
pub struct Ledger {
    pub learnings: Vec<Learning>,
    pub retired: Vec<Retired>,
    /// The active learnings, in ledger order.
    active: Vec<Learning>,
    /// The fingerprints whose last line is a `retired` line.
    retired_now: BTreeSet<String>,
}

impl Ledger {
    /// The learnings that no later `retired` line retires, in ledger order.
    pub fn active(&self) -> Vec<Learning> {
        self.active.clone()
    }

    /// Whether the last line of a fingerprint is a `retired` line.
    pub fn is_retired(&self, fingerprint: &str) -> bool {
        self.retired_now.contains(fingerprint)
    }

    /// The number of fingerprints whose last line is a `retired` line.
    pub fn retired_count(&self) -> usize {
        self.retired_now.len()
    }
}

/// Reads and checks a ledger text. A learning line has the schema `adlc.learning/1`; a
/// `retired` line has the schema `adlc.learning-retired/1` and names an earlier learning that
/// is still active at that line. Any other line refuses `learn-ledger`.
pub fn parse_ledger(text: &str) -> Result<Ledger, Refusal> {
    let mut ledger = Ledger::default();
    for (at, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let bad = |why: &str| propose::ledger_refusal(at + 1, why);
        let value: Value = serde_json::from_str(line).map_err(|_| bad("not the schema"))?;
        if value["schema"] == RETIRED_SCHEMA {
            let retired: Retired =
                serde_json::from_value(value).map_err(|_| bad("not the schema"))?;
            if let Some(why) = retired.problem() {
                return Err(bad(why));
            }
            let named = ledger
                .learnings
                .iter()
                .any(|l| l.id == retired.id && l.fingerprint == retired.fingerprint);
            if !named {
                return Err(bad("retired names no earlier learning"));
            }
            if ledger.retired_now.contains(&retired.fingerprint) {
                return Err(bad("retired twice"));
            }
            ledger.active.retain(|l| l.id != retired.id);
            ledger.retired_now.insert(retired.fingerprint.clone());
            ledger.retired.push(retired);
        } else {
            let learning: Learning =
                serde_json::from_value(value).map_err(|_| bad("not the schema"))?;
            if let Some(why) = learning.problem() {
                return Err(bad(why));
            }
            ledger.retired_now.remove(&learning.fingerprint);
            ledger.active.push(learning.clone());
            ledger.learnings.push(learning);
        }
    }
    Ok(ledger)
}

/// The `learn.retire` settings of the base config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The newest runs that held a learning, in a row, in which its cluster did not recur.
    pub quiet_runs: usize,
    /// How far back, in days, the decay window reads runs.
    pub days: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quiet_runs: DEFAULT_QUIET_RUNS,
            days: DEFAULT_DAYS,
        }
    }
}

fn bad_settings(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "config",
        message,
        format!(
            "Set learn.retire in the root .adlc/config.json of the default branch to {{\"quietRuns\": N, \"days\": D}} with N from {MIN_QUIET_RUNS} to {MAX_QUIET_RUNS} and D from {MIN_DAYS} to {MAX_DAYS}, or remove it to use {DEFAULT_QUIET_RUNS} and {DEFAULT_DAYS}, then run the adlc-next command again."
        ),
    )
    .for_owner()
}

/// The `learn.retire` settings of a config text. No file, no `learn` section or no `retire`
/// key uses the defaults. A key or value outside the schema refuses `config`, so a typing
/// error never makes retirement faster.
pub fn settings(config: Option<&[u8]>) -> Result<Settings, Refusal> {
    let Some(bytes) = config else {
        return Ok(Settings::default());
    };
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| bad_settings("The base .adlc/config.json is not valid JSON."))?;
    let Some(learn) = value.get("learn") else {
        return Ok(Settings::default());
    };
    let Some(retire) = learn.get("retire") else {
        return Ok(Settings::default());
    };
    let retire = retire
        .as_object()
        .ok_or_else(|| bad_settings("learn.retire in .adlc/config.json is not an object."))?;
    if let Some(key) = retire
        .keys()
        .find(|key| !["quietRuns", "days"].contains(&key.as_str()))
    {
        return Err(bad_settings(format!(
            "learn.retire.{key} in .adlc/config.json is not a known key."
        )));
    }
    let number = |key: &str, min: u64, max: u64, default: u64| -> Result<u64, Refusal> {
        match retire.get(key) {
            None => Ok(default),
            Some(value) => value
                .as_u64()
                .filter(|n| (min..=max).contains(n))
                .ok_or_else(|| {
                    bad_settings(format!(
                        "learn.retire.{key} in .adlc/config.json is not a whole number from {min} to {max}."
                    ))
                }),
        }
    };
    Ok(Settings {
        quiet_runs: number(
            "quietRuns",
            MIN_QUIET_RUNS as u64,
            MAX_QUIET_RUNS as u64,
            DEFAULT_QUIET_RUNS as u64,
        )? as usize,
        days: number("days", MIN_DAYS, MAX_DAYS, DEFAULT_DAYS)?,
    })
}

/// The newest runs in a row in which the cluster did not recur. `recurred` holds, newest
/// first, whether each run that held the learning recurred.
pub fn quiet_runs(recurred: &[bool]) -> usize {
    recurred.iter().take_while(|recurred| !**recurred).count()
}

/// Whether a learning decayed: its cluster did not recur in the newest `quietRuns` runs that
/// held it. Fewer held runs than that never decay, so a quiet repository keeps its learnings.
pub fn decayed(recurred: &[bool], settings: &Settings) -> bool {
    quiet_runs(recurred) >= settings.quiet_runs
}

/// Where a learning's text stands in its target file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Located {
    /// The file, the section or the line is gone.
    Gone,
    /// The text is there but does not match its template, or it appears more than once.
    Edited,
    /// The text matches its template. `lines` is the half-open range of lines that the
    /// learning owns. `folders` are the folders that the text names, and `more` says whether
    /// it names more than it shows.
    Intact {
        lines: (usize, usize),
        folders: Vec<String>,
        more: bool,
    },
}

/// `<n> <one|many><rest>`: the rest after a count phrase, such as "3 merged runs".
fn after_count<'a>(text: &'a str, one: &str, many: &str) -> Option<&'a str> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let count: usize = text[..digits].parse().ok()?;
    let rest = text[digits..].strip_prefix(' ')?;
    let word = if count == 1 { one } else { many };
    rest.strip_prefix(word)
}

/// A candidate with a learning's fields and the counts of one run, to rebuild its template.
fn candidate_of(learning: &Learning) -> Candidate {
    Candidate {
        form: learning.form,
        fingerprint: learning.fingerprint.clone(),
        check: learning.check.clone(),
        category: learning.category.clone(),
        scope: learning.scope.clone(),
        runs: [0].into(),
        tickets: 1,
        severity: None,
        buckets: [learning.scope.clone()].into(),
    }
}

/// Whether a source line matches the template line `want` with any counts.
fn source_matches(got: &str, want: &str) -> bool {
    let Some(at) = want.find(" here in ") else {
        return false;
    };
    let Some(rest) = got.strip_prefix(&want[..at + " here in ".len()]) else {
        return false;
    };
    after_count(rest, "merged run", "merged runs")
        .and_then(|rest| rest.strip_prefix(" across "))
        .and_then(|rest| after_count(rest, "ticket", "tickets"))
        == Some(".")
}

/// Whether `got` matches the template lines `want`, with any counts in the source line.
fn template_matches(got: &[&str], want: &str) -> bool {
    let want: Vec<&str> = want.lines().collect();
    got.len() == want.len()
        && got.iter().zip(&want).all(|(got, want)| {
            got == want || (want.starts_with("- Source: ") && source_matches(got, want))
        })
}

/// Whether the lines after a lint rule's prose are one `adlc-lint` block whose only rule is the
/// learning's error rule. The matcher is not compared: it comes from the pack data of the
/// version that wrote it.
fn lint_block_matches(learning: &Learning, lines: &[&str]) -> bool {
    let fence = format!("```{}", adlc_packs::team_lint::BLOCK);
    let [blank, open, block @ .., close] = lines else {
        return false;
    };
    if !blank.is_empty() || *open != fence || *close != "```" {
        return false;
    }
    let Ok(doc) = serde_json::from_str::<Value>(&block.join("\n")) else {
        return false;
    };
    let rules = doc["rules"].as_array();
    doc["schema"] == "adlc.lint/1"
        && rules.is_some_and(|rules| rules.len() == 1)
        && doc["rules"][0]["id"] == learning.id.as_str()
        && doc["rules"][0]["severity"] == "error"
}

/// Whether a rule section matches its template. A lint rule whose check is no longer learnable
/// has no template: only its block is checked, and the proposal finds it rotten.
fn rule_matches(learning: &Learning, section: &[&str]) -> bool {
    let candidate = candidate_of(learning);
    match learning.form {
        Form::ReviewRule => template_matches(section, &propose::rule_text(&candidate)),
        Form::LintRule => {
            let prose_lines = match propose::lint_text(&candidate) {
                Some((prose, _)) => {
                    let count = prose.lines().count();
                    if section.len() < count || !template_matches(&section[..count], &prose) {
                        return false;
                    }
                    count
                }
                None => section
                    .iter()
                    .position(|line| line.starts_with("```"))
                    .map_or(section.len(), |at| at.saturating_sub(1)),
            };
            lint_block_matches(learning, &section[prose_lines..])
        }
        Form::AgentsNote | Form::Skill => false,
    }
}

fn locate_rule(learning: &Learning, lines: &[&str]) -> Located {
    let header = match learning.form {
        Form::LintRule => format!("## Learned lint rule `{}`", learning.id),
        _ => format!("## Learned rule `{}`", learning.id),
    };
    let starts: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| **line == header)
        .map(|(at, _)| at)
        .collect();
    let start = match starts.as_slice() {
        [] => {
            // The id elsewhere in the file means a person moved or rewrote the section.
            return if lines.iter().any(|line| line.contains(&learning.id)) {
                Located::Edited
            } else {
                Located::Gone
            };
        }
        [start] => *start,
        _ => return Located::Edited,
    };
    let end = lines[start + 1..]
        .iter()
        .position(|line| line.starts_with("## ") || line.starts_with("# "))
        .map_or(lines.len(), |at| start + 1 + at);
    let mut body_end = end;
    while body_end > start && lines[body_end - 1].trim().is_empty() {
        body_end -= 1;
    }
    if !rule_matches(learning, &lines[start..body_end]) {
        return Located::Edited;
    }
    // At the end of the file, the blank lines before the section go too, as `append_block`
    // added them.
    let mut from = start;
    if end == lines.len() {
        while from > 0 && lines[from - 1].trim().is_empty() {
            from -= 1;
        }
    }
    Located::Intact {
        lines: (from, end),
        folders: vec![learning.scope.clone()],
        more: false,
    }
}

/// The folders of a note: `` `a`, `b`, `c` `` with an optional ` and N more folders`.
fn note_folders(text: &str) -> Option<(Vec<String>, bool)> {
    let (shown, more) = match text.rfind(" and ") {
        Some(at) if after_count(&text[at + 5..], "more folder", "more folders") == Some("") => {
            (&text[..at], true)
        }
        _ => (text, false),
    };
    let folders: Vec<String> = shown
        .split(", ")
        .map(|span| {
            span.strip_prefix('`')
                .and_then(|span| span.strip_suffix('`'))
                .filter(|folder| sanitize::bucket_ok(folder))
                .map(str::to_string)
        })
        .collect::<Option<_>>()?;
    (1..=3).contains(&folders.len()).then_some((folders, more))
}

fn locate_note(learning: &Learning, lines: &[&str]) -> Located {
    let prefix = format!("- `{}`:", learning.id);
    let found: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains(&format!("`{}`", learning.id)))
        .map(|(at, _)| at)
        .collect();
    let at = match found.as_slice() {
        [] => return Located::Gone,
        [at] if lines[*at].starts_with(&prefix) => *at,
        _ => return Located::Edited,
    };
    // The note must sit inside the learned section.
    let start = lines.iter().position(|line| *line == SECTION_START);
    let end = lines.iter().position(|line| *line == SECTION_END);
    let inside = matches!((start, end), (Some(start), Some(end)) if start < at && at < end);
    let category = &learning.category;
    let parsed = lines[at]
        .strip_prefix(&format!(
            "- `{}`: reviewers confirmed `{category}` findings in ",
            learning.id
        ))
        .and_then(|rest| after_count(rest, "merged run", "merged runs"))
        .and_then(|rest| rest.strip_prefix(", in "))
        .and_then(|rest| {
            rest.strip_suffix(&format!(
                ". Before you finish a change, check it for `{category}` problems."
            ))
        })
        .and_then(note_folders);
    match parsed {
        Some((folders, more)) if inside => Located::Intact {
            lines: (at, at + 1),
            folders,
            more,
        },
        _ => Located::Edited,
    }
}

/// A skill is its whole file. It is intact when every line matches its template, with any
/// counts in the source line. The id elsewhere means a person rewrote it.
fn locate_skill(learning: &Learning, lines: &[&str]) -> Located {
    let mut end = lines.len();
    while end > 0 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    let want = propose::skill_text(&candidate_of(learning));
    if template_matches(&lines[..end], &want) {
        return Located::Intact {
            lines: (0, lines.len()),
            folders: vec![learning.scope.clone()],
            more: false,
        };
    }
    if lines.iter().any(|line| line.contains(&learning.id)) {
        Located::Edited
    } else {
        Located::Gone
    }
}

/// Where a learning's text stands in the text of its target file (`None` when the file is
/// gone). Only the learning's own section or line counts, found by its id.
pub fn locate(learning: &Learning, text: Option<&str>) -> Located {
    let Some(text) = text else {
        return Located::Gone;
    };
    let lines: Vec<&str> = text.lines().collect();
    match learning.form {
        Form::ReviewRule | Form::LintRule => locate_rule(learning, &lines),
        Form::AgentsNote => locate_note(learning, &lines),
        Form::Skill => locate_skill(learning, &lines),
    }
}

/// The text without the lines `from..to`. An empty result has no line break.
fn without_lines(text: &str, (from, to): (usize, usize)) -> String {
    let kept: Vec<&str> = text
        .lines()
        .enumerate()
        .filter(|(at, _)| *at < from || *at >= to)
        .map(|(_, line)| line)
        .collect();
    if kept.is_empty() {
        String::new()
    } else {
        format!("{}\n", kept.join("\n"))
    }
}

/// Whether `new` only removes lines of `old`: it keeps the rest in order and adds none.
pub fn subtractive(old: &str, new: &str) -> bool {
    propose::additive(new, old)
}

/// The lines of `old` that `new` removes, joined.
fn removed_lines(old: &str, new: &str) -> String {
    let mut kept = new.lines().peekable();
    let mut removed = String::new();
    for line in old.lines() {
        if kept.peek() == Some(&line) {
            kept.next();
        } else {
            removed.push_str(line);
            removed.push('\n');
        }
    }
    removed
}

/// The options of `learn propose --retire`.
#[derive(Clone, Debug)]
pub struct Options {
    pub open_pr: bool,
    /// A new file outside the working tree that receives the learn statement.
    pub statement: Option<PathBuf>,
    /// Now, in seconds since the Unix epoch.
    pub now: u64,
}

/// One learning that the proposal retires.
struct Retirement {
    learning: Learning,
    reason: Reason,
    held: usize,
    quiet: usize,
}

fn no_base() -> Refusal {
    Refusal::new(
        "learn-no-base",
        "Cannot find the default branch to read the ledger and the learn settings.",
        "Fetch origin so that refs/remotes/origin/HEAD, main or master names a commit, then run adlc-next learn propose --retire again.",
    )
}

/// The default branch commit.
pub(crate) fn default_base(top: &Path) -> Result<String, Refusal> {
    match adlc_evidence::default_base(top) {
        Ok(adlc_evidence::DefaultBase::Found(reference)) => crate::git::git(
            top,
            &["rev-parse", "--verify", "--end-of-options", reference],
        )
        .map(|text| text.trim().to_string())
        .map_err(|_| no_base()),
        _ => Err(no_base()),
    }
}

/// Whether the code of a folder is gone from `base`: the folder holds no file other than a
/// `REVIEW.md`. The root never rots, and a tree that cannot be listed keeps the learning.
fn code_gone(top: &Path, base: &str, folder: &str) -> bool {
    if folder == "." || !sanitize::bucket_ok(folder) {
        return false;
    }
    let prefix = format!("{folder}/");
    crate::git::git(
        top,
        &["ls-tree", "-r", "-z", "--name-only", base, "--", &prefix],
    )
    .is_ok_and(|listing| {
        listing
            .split('\0')
            .filter(|path| path.starts_with(&prefix))
            .all(|path| path.rsplit('/').next() == Some("REVIEW.md"))
    })
}

/// What became of a folder's code between the learning's base and the current base.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// The folder still holds code.
    Kept,
    /// Every file that the folder held at the learning's base was deleted, not moved.
    Deleted,
    /// The code may have moved, or the history cannot tell.
    Uncertain,
}

/// What became of `folder` from `from`, the base commit that the learning came from, to
/// `base`. A file renamed or moved out of the folder, a base that is not present locally, or a
/// folder with no file at `from` is uncertain. Only a folder whose files were all deleted rots.
fn folder_fate(top: &Path, from: &str, base: &str, folder: &str) -> Fate {
    if !code_gone(top, base, folder) {
        return Fate::Kept;
    }
    let present = crate::git::git(
        top,
        &[
            "cat-file",
            "-e",
            "--end-of-options",
            &format!("{from}^{{commit}}"),
        ],
    )
    .is_ok();
    if !present {
        return Fate::Uncertain;
    }
    let prefix = format!("{folder}/");
    let Ok(listing) = crate::git::git(
        top,
        &["ls-tree", "-r", "-z", "--name-only", from, "--", &prefix],
    ) else {
        return Fate::Uncertain;
    };
    let old: Vec<&str> = listing
        .split('\0')
        .filter(|path| path.starts_with(&prefix))
        .filter(|path| path.rsplit('/').next() != Some("REVIEW.md"))
        .collect();
    if old.is_empty() {
        return Fate::Uncertain;
    }
    // Rename detection over the whole tree, so a move to any folder shows as a rename.
    let Ok(diff) = crate::git::git(
        top,
        &[
            "diff",
            "--no-ext-diff",
            "--find-renames",
            "--name-status",
            "-z",
            "--end-of-options",
            from,
            base,
        ],
    ) else {
        return Fate::Uncertain;
    };
    let mut deleted = BTreeSet::new();
    let mut fields = diff.split('\0').filter(|field| !field.is_empty());
    while let Some(status) = fields.next() {
        let Some(path) = fields.next() else { break };
        match status.as_bytes().first() {
            Some(b'R' | b'C') => {
                // The new path follows; a source in the folder moved.
                if fields.next().is_none() {
                    break;
                }
                if old.contains(&path) {
                    return Fate::Uncertain;
                }
            }
            Some(b'D') => {
                deleted.insert(path);
            }
            _ => {}
        }
    }
    if old.iter().all(|path| deleted.contains(path)) {
        Fate::Deleted
    } else {
        Fate::Uncertain
    }
}

/// The ids of the active learnings in the ledger of a commit. A ledger that cannot be read
/// holds none.
pub(crate) fn held_ids(top: &Path, commit: &str) -> BTreeSet<String> {
    propose::base_ledger_text(top, commit)
        .ok()
        .flatten()
        .and_then(|text| parse_ledger(&text).ok())
        .map(|ledger| ledger.active().into_iter().map(|l| l.id).collect())
        .unwrap_or_default()
}

fn form_name(form: Form) -> &'static str {
    match form {
        Form::ReviewRule => "review rule",
        Form::LintRule => "lint rule",
        Form::AgentsNote => "agents note",
        Form::Skill => "skill",
    }
}

/// Proposes to retire learnings that no longer earn their keep. A dry run writes nothing;
/// `open_pr` opens one pull request through the host.
pub fn retire(cwd: &Path, options: Options, host: &dyn Host) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let top = &repo.top;
    let base = default_base(top)?;
    let config = propose::base_file(top, &base, ROOT_CONFIG).map_err(|why| {
        bad_settings(format!(
            "Cannot read {ROOT_CONFIG} of the default branch ({why})."
        ))
    })?;
    let settings = settings(config.as_deref().map(str::as_bytes))?;
    let window = Window {
        days: settings.days,
        runs: MAX_WINDOW_RUNS,
        now: options.now,
    };
    let gathered = gather(top, window, &|| super::identity_host(top))?;
    if gathered.base != base {
        return Err(Refusal::new(
            "learn-no-base",
            "The default branch moved while the ledger was read.",
            "Run adlc-next learn propose --retire again.",
        ));
    }
    if options.open_pr {
        let open = host.open_learn_pulls()?;
        if !open.is_empty() {
            return Err(Refusal::new(
                "learn-pr-open",
                format!(
                    "A learn pull request is already open: #{}. Only one is open at a time.",
                    open[0]
                ),
                "Merge or close the open learn pull request, then run adlc-next learn propose --retire --open-pr again.",
            ));
        }
        propose::prune_learn_branches(host);
    }

    let mut certificates: Vec<&str> = gathered
        .runs
        .iter()
        .map(|(run, _)| run.certificate.as_str())
        .collect();
    certificates.sort_unstable();
    let input_digest = adlc_evidence::sha256(
        json!({"mode": "retire", "base": base, "days": window.days, "runs": window.runs,
            "quietRuns": settings.quiet_runs, "certificates": certificates})
        .to_string()
        .as_bytes(),
    );

    let ledger_text = propose::base_ledger_text(top, &base)?;
    let ledger = parse_ledger(ledger_text.as_deref().unwrap_or_default())?;
    let active = ledger.active();

    // Which runs held each learning: the ledger of each certified commit, newest run first.
    let mut held_at: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    if !active.is_empty() {
        for (_, subject) in &gathered.runs {
            if !held_at.contains_key(subject.as_str()) {
                held_at.insert(subject, held_ids(top, subject));
            }
        }
    }

    let mut found = Vec::new();
    let mut skipped = Vec::new();
    let mut kept = 0;
    for learning in active {
        let skip = |reason: &str| {
            json!({"id": learning.id, "form": learning.form, "category": learning.category,
                "scope": learning.scope, "reason": reason})
        };
        // The security floor (§11.2) is never loosened, so its learnings are never retired.
        if adlc_review::controls::FLOOR_REVIEWERS.contains(&learning.category.as_str()) {
            skipped.push(skip("floor"));
            continue;
        }
        let held: Vec<&RunInput> = gathered
            .runs
            .iter()
            .filter(|(_, subject)| {
                held_at
                    .get(subject.as_str())
                    .is_some_and(|ids| ids.contains(&learning.id))
            })
            .map(|(run, _)| run)
            .collect();
        let tracked = Tracked::from(&learning);
        let recurred: Vec<bool> = held
            .iter()
            .map(|run| run.fingerprints.iter().any(|fp| recurs_for(&tracked, fp)))
            .collect();
        let quiet = quiet_runs(&recurred);
        let text = match propose::base_file(top, &base, &learning.target) {
            Ok(text) => text,
            Err(why) => {
                skipped.push(skip(why));
                continue;
            }
        };
        let reason = match locate(&learning, text.as_deref()) {
            Located::Gone => Some(Reason::TargetGone),
            Located::Edited => Some(Reason::TargetEdited),
            Located::Intact { folders, more, .. } => {
                // A lint rule's source is its built-in advice rule: a check that is no longer
                // learnable has no pattern left to copy.
                let check_gone = learning.form == Form::LintRule
                    && !learning
                        .check
                        .as_deref()
                        .is_some_and(adlc_packs::learned_lint::learnable);
                let fates: Vec<Fate> = if more {
                    // A note that names more folders than it shows never rots.
                    vec![Fate::Kept]
                } else {
                    folders
                        .iter()
                        .map(|folder| folder_fate(top, &learning.window.base, &base, folder))
                        .collect()
                };
                if check_gone || fates.iter().all(|fate| *fate == Fate::Deleted) {
                    Some(Reason::Rot)
                } else if !fates.contains(&Fate::Kept) {
                    // The code may have moved. When in doubt, the learning stays.
                    skipped.push(skip("uncertain"));
                    continue;
                } else if decayed(&recurred, &settings) {
                    Some(Reason::Decayed)
                } else {
                    None
                }
            }
        };
        match reason {
            Some(reason) => found.push(Retirement {
                learning,
                reason,
                held: held.len(),
                quiet,
            }),
            None => kept += 1,
        }
    }
    found.sort_by(|a, b| {
        a.reason
            .cmp(&b.reason)
            .then_with(|| a.learning.id.cmp(&b.learning.id))
    });
    for over in found.split_off(found.len().min(MAX_LEARNINGS)) {
        skipped.push(json!({"id": over.learning.id, "form": over.learning.form,
            "category": over.learning.category, "scope": over.learning.scope,
            "reason": "over-limit"}));
    }

    // The new contents of each touched file: `None` deletes it.
    let mut files: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
    let mut lines = Vec::new();
    for retirement in &found {
        let learning = &retirement.learning;
        if retirement.reason.removes() {
            let current = match files.get(&learning.target) {
                Some((_, new)) => new.clone(),
                None => propose::base_file(top, &base, &learning.target)
                    .ok()
                    .flatten(),
            };
            if let Located::Intact { lines: range, .. } = locate(learning, current.as_deref()) {
                let old = current.unwrap_or_default();
                let new = without_lines(&old, range);
                let base_old = files
                    .get(&learning.target)
                    .map_or(Some(old.clone()), |(old, _)| old.clone());
                // A rule file that only held learned rules goes. AGENTS.md always stays.
                let new =
                    (learning.form == Form::AgentsNote || !new.trim().is_empty()).then_some(new);
                files.insert(learning.target.clone(), (base_old, new));
            }
            if let Some(dir) = &learning.probes {
                for name in PROBE_FILES {
                    let path = format!("{dir}/{name}");
                    if let Ok(Some(old)) = propose::base_file(top, &base, &path) {
                        files.insert(path, (Some(old), None));
                    }
                }
            }
        }
        let line = Retired {
            schema: RETIRED_SCHEMA.into(),
            id: learning.id.clone(),
            fingerprint: learning.fingerprint.clone(),
            reason: retirement.reason,
            held_runs: retirement.held,
            quiet_runs: retirement.quiet,
            window: LedgerWindow {
                days: window.days,
                runs: window.runs,
                base: base.clone(),
            },
            input_digest: input_digest.clone(),
        };
        if let Some(why) = line.problem() {
            return Err(Refusal::new(
                "learn-ledger",
                format!(
                    "The retired line of {} breaks the schema ({why}).",
                    learning.id
                ),
                "Report this as a bug in adlc-next; nothing was written.",
            ));
        }
        lines.push(line);
    }
    if !lines.is_empty() {
        let old = ledger_text.clone().unwrap_or_default();
        let mut new = old.clone();
        if !new.is_empty() && !new.ends_with('\n') {
            new.push('\n');
        }
        for line in &lines {
            new.push_str(&serde_json::to_string(line).expect("ledger JSON"));
            new.push('\n');
        }
        // The new ledger must still read, with each retired line in place.
        parse_ledger(&new)?;
        files.insert(LEDGER_PATH.into(), (ledger_text.clone(), Some(new)));
    }
    for (path, (old, new)) in &files {
        let old = old.as_deref().unwrap_or_default();
        let ok = match new {
            None => true,
            Some(new) if path == LEDGER_PATH => propose::additive(old, new),
            Some(new) => subtractive(old, new),
        };
        if !ok {
            return Err(Refusal::new(
                "learn-not-subtractive",
                format!("The retire proposal would add or change a line of {path}."),
                "Report this as a bug in adlc-next; a retire proposal only removes a learning's own lines and adds ledger lines.",
            ));
        }
    }

    let branch = format!(
        "{RETIRE_BRANCH_PREFIX}{}-{}",
        &base[..12],
        &input_digest["sha256:".len().."sha256:".len() + 8]
    );
    let title = format!(
        "chore(learn): retire {}",
        plural(
            found.len(),
            "learning that no longer earns its keep",
            "learnings that no longer earn their keep"
        )
    );
    let body = pull_body(&found, &settings, &window, &base, &input_digest);
    sanitize::check(&body, Profile::Prose, MAX_BODY_BYTES).map_err(|reject| {
        Refusal::new(
            "learn-sanitize",
            format!(
                "The pull request body failed the sanitizer ({}).",
                reject.code()
            ),
            "Report this as a bug in adlc-next; nothing was written.",
        )
    })?;

    let file_list: Vec<Value> = files
        .iter()
        .map(|(path, (old, new))| {
            let old = old.as_deref().unwrap_or_default();
            match new {
                None => json!({"path": path, "mode": "delete", "added": "", "removed": old}),
                Some(new) if path == LEDGER_PATH => {
                    let added = new.strip_prefix(old).unwrap_or(new);
                    let mode = if old.is_empty() { "create" } else { "add" };
                    json!({"path": path, "mode": mode, "added": added, "removed": ""})
                }
                Some(new) => json!({"path": path, "mode": "remove", "added": "",
                    "removed": removed_lines(old, new)}),
            }
        })
        .collect();
    let shown: Vec<Value> = found
        .iter()
        .map(|r| {
            json!({"id": r.learning.id, "form": r.learning.form, "category": r.learning.category,
                "scope": r.learning.scope, "target": r.learning.target, "reason": r.reason,
                "heldRuns": r.held, "quietRuns": r.quiet})
        })
        .collect();
    let mut reply = json!({
        "ok": true,
        "dryRun": !options.open_pr,
        "mode": "retire",
        "window": {"days": window.days, "runs": window.runs, "base": base},
        "settings": {"quietRuns": settings.quiet_runs, "days": settings.days},
        "runs": gathered.counts(),
        "inputDigest": input_digest,
        "retirements": shown,
        "skipped": skipped,
        "kept": kept,
        "files": file_list,
        "pullRequest": null,
        "opened": null,
    });
    let hashed: BTreeMap<String, Option<String>> = files
        .iter()
        .map(|(path, (_, new))| (path.clone(), new.clone()))
        .collect();
    let statement = super::ci::statement(&super::ci::Inputs {
        base: &base,
        days: window.days,
        runs: window.runs,
        ledger: ledger_text.as_deref(),
        certificates: gathered
            .runs
            .iter()
            .map(|(run, _)| run.certificate.as_str())
            .collect(),
        counted: gathered.runs.len(),
        input_digest: &input_digest,
        proposal: (!found.is_empty()).then_some((branch.as_str(), &hashed)),
    });
    let stored = super::ci::stored(&statement);
    reply["statement"] = statement;
    reply["statementDigest"] = json!(adlc_evidence::sha256(stored.as_bytes()));
    if let Some(path) = &options.statement {
        propose::write_statement(top, path, &stored)?;
    }
    if found.is_empty() {
        return Ok(reply);
    }
    let base_branch = propose::base_branch(top, gathered.base_ref).ok_or_else(|| {
        Refusal::new(
            "learn-no-base",
            "Cannot name the default branch for the pull request base.",
            "Run `git remote set-head origin --auto`, then run adlc-next learn propose --retire again.",
        )
    })?;
    reply["pullRequest"] =
        json!({"title": title, "body": body, "branch": branch, "base": base_branch});
    if !options.open_pr {
        return Ok(reply);
    }
    let draft = Draft {
        base_branch,
        base: base.clone(),
        branch,
        title: title.clone(),
        body,
        message: format!("{title}\n\nInput digest: {input_digest}\n"),
        files: hashed
            .iter()
            .filter_map(|(path, new)| Some((path.clone(), new.clone()?)))
            .collect(),
        deleted: hashed
            .iter()
            .filter(|(_, new)| new.is_none())
            .map(|(path, _)| path.clone())
            .collect(),
    };
    let (number, url) = host.open_pull(&draft)?;
    reply["opened"] = json!({"number": number, "url": url});
    Ok(reply)
}

/// The pull request body, from structured fields and fixed text only.
fn pull_body(
    found: &[Retirement],
    settings: &Settings,
    window: &Window,
    base: &str,
    digest: &str,
) -> String {
    let mut body = String::from(
        "This pull request proposes to retire learnings that no longer earn their keep. A person reviews and merges it. Nothing changes until it merges.\n\n| Id | Form | Target | Category | Scope | Reason | Held runs | Quiet runs |\n|---|---|---|---|---|---|---|---|\n",
    );
    for r in found {
        let l = &r.learning;
        body.push_str(&format!(
            "| `{}` | {} | `{}` | `{}` | {} | `{}` | {} | {} |\n",
            l.id,
            form_name(l.form),
            l.target,
            l.category,
            if l.scope == ANY_SCOPE {
                "whole repository".to_string()
            } else {
                format!("`{}`", l.scope)
            },
            r.reason.code(),
            r.held,
            r.quiet,
        ));
    }
    body.push_str("\n## Reasons\n\n");
    let reasons: BTreeSet<Reason> = found.iter().map(|r| r.reason).collect();
    for reason in reasons {
        body.push_str(&format!("- `{}`: {}\n", reason.code(), reason.explain()));
    }
    body.push_str(&format!(
        "\n## Input\n\n- Decay window: the newest {} of the last {} days.\n- A learning decays after {} in a row, among the runs that held it, without its cluster.\n- Base: `{base}`.\n- Input digest: `{digest}`.\n- Each retired learning gets one `retired` line in `{LEDGER_PATH}`. A retired learning is not proposed again by the learn job.\n",
        plural(window.runs, "run", "runs"),
        settings.days,
        plural(settings.quiet_runs, "run", "runs"),
    ));
    body.push_str("\n## Review checklist\n\n- [ ] Each retired learning no longer helps.\n- [ ] Only the learning's own lines and probe files go.\n- [ ] Close this pull request to keep every learning. Remove a learning from it to keep that one.\n");
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learn::propose::{LEDGER_SCHEMA, probe_dir};
    use crate::learn::{Kind, fingerprint_id};

    fn learning(form: Form, category: &str, scope: &str) -> Learning {
        let fingerprint = fingerprint_id(Kind::Review, category, scope, None);
        let id = learning_id(&fingerprint);
        Learning {
            schema: LEDGER_SCHEMA.into(),
            id: id.clone(),
            fingerprint,
            check: None,
            form,
            category: category.into(),
            scope: scope.into(),
            target: propose::target(form, scope),
            probes: (form == Form::ReviewRule).then(|| probe_dir(&id)),
            evidence: vec![propose::EvidenceRef {
                ticket: "T-1".into(),
                certificate: "a".repeat(40),
            }],
            baseline: propose::Baseline {
                recurring_runs: 3,
                window_runs: 9,
            },
            window: LedgerWindow {
                days: 60,
                runs: 50,
                base: "b".repeat(40),
            },
            input_digest: format!("sha256:{}", "c".repeat(64)),
        }
    }

    fn retired(of: &Learning) -> Retired {
        Retired {
            schema: RETIRED_SCHEMA.into(),
            id: of.id.clone(),
            fingerprint: of.fingerprint.clone(),
            reason: Reason::Decayed,
            held_runs: 60,
            quiet_runs: 55,
            window: LedgerWindow {
                days: 90,
                runs: MAX_WINDOW_RUNS,
                base: "d".repeat(40),
            },
            input_digest: format!("sha256:{}", "e".repeat(64)),
        }
    }

    fn line<T: Serialize>(value: &T) -> String {
        serde_json::to_string(value).unwrap()
    }

    #[test]
    fn a_retired_line_retires_one_earlier_learning() {
        let rule = learning(Form::ReviewRule, "correctness", "src");
        let text = format!("{}\n{}\n", line(&rule), line(&retired(&rule)));
        let ledger = parse_ledger(&text).unwrap();
        assert_eq!(ledger.learnings.len(), 1);
        assert!(ledger.active().is_empty());
        // Twice, or before its learning, refuses.
        let twice = format!("{text}{}\n", line(&retired(&rule)));
        assert_eq!(parse_ledger(&twice).unwrap_err().code, "learn-ledger");
        let early = format!("{}\n{}\n", line(&retired(&rule)), line(&rule));
        assert_eq!(parse_ledger(&early).unwrap_err().code, "learn-ledger");
        // A learning line after its `retired` line makes it active again, and it can be
        // retired again after that.
        let again = format!("{text}{}\n", line(&rule));
        let ledger = parse_ledger(&again).unwrap();
        assert_eq!(ledger.active(), std::slice::from_ref(&rule));
        assert!(!ledger.is_retired(&rule.fingerprint));
        assert_eq!(ledger.retired_count(), 0);
        let ledger = parse_ledger(&format!("{again}{}\n", line(&retired(&rule)))).unwrap();
        assert!(ledger.active().is_empty());
        assert!(ledger.is_retired(&rule.fingerprint));
        assert_eq!(ledger.retired_count(), 1);
        // A field outside the schema refuses.
        let mut extra = serde_json::to_value(retired(&rule)).unwrap();
        extra["note"] = json!("Synthetic free text");
        let text = format!("{}\n{extra}\n", line(&rule));
        assert_eq!(parse_ledger(&text).unwrap_err().code, "learn-ledger");
        let mut bad = retired(&rule);
        bad.quiet_runs = 0;
        assert_eq!(bad.problem(), Some("runs"));
        bad.reason = Reason::TargetGone;
        assert_eq!(bad.problem(), None);
        bad.window.base = bad
            .window
            .base
            .to_uppercase()
            .replace(char::is_numeric, "A");
        assert_eq!(bad.problem(), Some("window"));
        let mut bad = retired(&rule);
        bad.reason = Reason::TargetGone;
        bad.input_digest = bad
            .input_digest
            .to_uppercase()
            .replace("SHA256:", "sha256:");
        assert_ne!(bad.input_digest, retired(&rule).input_digest);
        assert_eq!(bad.problem(), Some("inputDigest"));
    }

    #[test]
    fn a_commit_holds_only_its_active_learnings() {
        // `stats` and the decay window read this: a retired learning is not held, and a
        // learning added back after its `retired` line is held again.
        let dir = crate::testutil::temp_repo("learn-retire-held-ids");
        let rule = learning(Form::ReviewRule, "correctness", "src");
        let git = |args: &[&str]| crate::testutil::git(&dir, args).unwrap().trim().to_string();
        let commit = |text: &str| {
            let path = dir.join(LEDGER_PATH);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            git(&["add", "-A"]);
            git(&["commit", "--quiet", "-m", "Ledger"]);
            git(&["rev-parse", "HEAD"])
        };
        let learned = format!("{}\n", line(&rule));
        let retired_text = format!("{learned}{}\n", line(&retired(&rule)));
        let again = format!("{retired_text}{}\n", line(&rule));
        let at_learned = commit(&learned);
        let at_retired = commit(&retired_text);
        let at_again = commit(&again);
        let one: BTreeSet<String> = [rule.id.clone()].into();
        assert_eq!(held_ids(&dir, &at_learned), one);
        assert!(held_ids(&dir, &at_retired).is_empty());
        assert_eq!(held_ids(&dir, &at_again), one);
    }

    #[test]
    fn a_rule_section_is_found_by_its_id_and_its_template() {
        let rule = learning(Form::ReviewRule, "correctness", "src");
        let mut candidate = Candidate {
            form: Form::ReviewRule,
            fingerprint: rule.fingerprint.clone(),
            check: None,
            category: rule.category.clone(),
            scope: rule.scope.clone(),
            runs: [0, 1, 2, 3].into(),
            tickets: 2,
            severity: None,
            buckets: ["src".to_string()].into(),
        };
        let section = propose::rule_text(&candidate);
        let text = format!("# Rules\n\nKeep it short.\n\n{section}");
        let Located::Intact { lines, .. } = locate(&rule, Some(&text)) else {
            panic!("intact");
        };
        let left = without_lines(&text, lines);
        assert_eq!(left, "# Rules\n\nKeep it short.\n");
        assert!(subtractive(&text, &left));
        // Other counts still match the template.
        candidate.runs = [0].into();
        candidate.tickets = 1;
        let one = format!("{}\n## Other\n\nText.\n", propose::rule_text(&candidate));
        let Located::Intact { lines, .. } = locate(&rule, Some(&one)) else {
            panic!("intact");
        };
        assert_eq!(without_lines(&one, lines), "## Other\n\nText.\n");
        // An edited line, a moved id or a missing section.
        let edited = text.replace("Check edge cases", "Check the edge cases");
        assert_eq!(locate(&rule, Some(&edited)), Located::Edited);
        assert_eq!(locate(&rule, Some("# Rules\n")), Located::Gone);
        assert_eq!(locate(&rule, None), Located::Gone);
        let moved = format!("# Rules\n\nSee `{}`.\n", rule.id);
        assert_eq!(locate(&rule, Some(&moved)), Located::Edited);
    }

    #[test]
    fn a_lint_rule_section_holds_its_prose_and_one_error_block() {
        let check = "rust-lint/dropped-error";
        let fingerprint = fingerprint_id(Kind::Review, "correctness", "src", Some(check));
        let id = learning_id(&fingerprint);
        let lint = Learning {
            id: id.clone(),
            fingerprint,
            check: Some(check.into()),
            form: Form::LintRule,
            probes: None,
            ..learning(Form::ReviewRule, "correctness", "src")
        };
        assert_eq!(lint.problem(), None);
        let mut candidate = candidate_of(&lint);
        candidate.runs = [0, 1, 2].into();
        candidate.tickets = 2;
        let (prose, block) = propose::lint_text(&candidate).unwrap();
        let section = format!("{prose}\n```{}\n{block}```\n", adlc_packs::team_lint::BLOCK);
        let text = format!("# Rules\n\n{section}");
        let Located::Intact { lines, .. } = locate(&lint, Some(&text)) else {
            panic!("intact: {text}");
        };
        assert_eq!(without_lines(&text, lines), "# Rules\n");
        // A block whose rule is not the learning's error rule is an edit.
        let warn = text.replace("\"severity\": \"error\"", "\"severity\": \"advice\"");
        assert_eq!(locate(&lint, Some(&warn)), Located::Edited);
        let other = text.replace(&format!("\"id\": \"{id}\""), "\"id\": \"x\"");
        assert_eq!(locate(&lint, Some(&other)), Located::Edited);
        let prose_edit = text.replace("for this folder only", "for this folder");
        assert_eq!(locate(&lint, Some(&prose_edit)), Located::Edited);
        // A review rule header does not find a lint rule.
        let renamed = text.replace("## Learned lint rule", "## Learned rule");
        assert_eq!(locate(&lint, Some(&renamed)), Located::Edited);
    }

    #[test]
    fn a_note_is_found_in_the_learned_section() {
        let note = learning(Form::AgentsNote, "tests", ANY_SCOPE);
        let candidate = Candidate {
            form: Form::AgentsNote,
            fingerprint: note.fingerprint.clone(),
            check: None,
            category: "tests".into(),
            scope: ANY_SCOPE.into(),
            runs: [0, 1, 2].into(),
            tickets: 2,
            severity: None,
            buckets: ["a", "b", "c", "d"].map(String::from).into(),
        };
        let line = propose::note_text(&candidate);
        let text =
            format!("# Agents\n\n{SECTION_START}\n## Learned notes\n\n{line}\n{SECTION_END}\n");
        match locate(&note, Some(&text)) {
            Located::Intact {
                lines,
                folders,
                more,
            } => {
                assert_eq!(folders, ["a", "b", "c"]);
                assert!(more);
                assert_eq!(
                    without_lines(&text, lines),
                    format!("# Agents\n\n{SECTION_START}\n## Learned notes\n\n{SECTION_END}\n")
                );
            }
            other => panic!("{other:?}"),
        }
        let outside = format!("# Agents\n\n{line}\n");
        assert_eq!(locate(&note, Some(&outside)), Located::Edited);
        let edited = text.replace("Before you finish", "When you finish");
        assert_eq!(locate(&note, Some(&edited)), Located::Edited);
        assert_eq!(locate(&note, Some("# Agents\n")), Located::Gone);
    }

    #[test]
    fn settings_have_safe_defaults_and_bounds() {
        assert_eq!(settings(None).unwrap(), Settings::default());
        assert_eq!(
            settings(Some(br#"{"learn":{"gate":"high"}}"#)).unwrap(),
            Settings::default()
        );
        assert_eq!(
            settings(Some(br#"{"learn":{"retire":{"quietRuns":20,"days":30}}}"#)).unwrap(),
            Settings {
                quiet_runs: 20,
                days: 30
            }
        );
        for bad in [
            r#"{"learn":{"retire":{"quietRuns":9}}}"#,
            r#"{"learn":{"retire":{"days":29}}}"#,
            r#"{"learn":{"retire":{"quietRuns":"50"}}}"#,
            r#"{"learn":{"retire":{"quietruns":50}}}"#,
            r#"{"learn":{"retire":true}}"#,
        ] {
            assert_eq!(
                settings(Some(bad.as_bytes())).unwrap_err().code,
                "config",
                "{bad}"
            );
        }
        // The gate parser accepts the retire key and refuses a bad value, so the closing
        // step and the retire proposal read the learn section the same way.
        let gate = |text: &str| super::super::learned::gate_setting(Some(text.as_bytes()));
        assert!(gate(r#"{"learn":{"gate":"high","retire":{"quietRuns":20}}}"#).is_ok());
        assert_eq!(
            gate(r#"{"learn":{"retire":{"quietRuns":1}}}"#)
                .unwrap_err()
                .code,
            "config"
        );
        assert!(!decayed(&[false; 49], &Settings::default()));
        assert!(decayed(&[false; 50], &Settings::default()));
        let mut recent = vec![false; 60];
        recent[10] = true;
        assert_eq!(quiet_runs(&recent), 10);
        assert!(!decayed(&recent, &Settings::default()));
    }
}
