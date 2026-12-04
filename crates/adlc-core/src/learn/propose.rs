//! `learn propose`: turn recurring, confirmed review findings into a pull request that a
//! person reviews (contract §7.1, "Propose learnings").
//!
//! The proposal is additive. It appends a nested `REVIEW.md` rule with probe diffs, or one
//! note in the learned section of `AGENTS.md`, or it creates one agent skill, and it adds one
//! ledger line for each learning. A dry
//! run, the default, writes nothing. `--open-pr` writes only through the host API: it never
//! changes the local checkout, and it never merges.

use super::sanitize::{self, Profile, Reject, SECTION_END, SECTION_START};
use super::{Kind, Outcome, RunInput, Window, fingerprint_id, gather};
use crate::refusal::Refusal;
use adlc_review::findings::Severity;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The schema of one ledger line.
pub const LEDGER_SCHEMA: &str = "adlc.learning/1";
/// The schema of a probe description.
pub const PROBE_SCHEMA: &str = "adlc.review-probe/1";
/// The ledger file, from the repository root.
pub const LEDGER_PATH: &str = ".adlc/learnings/ledger.jsonl";
/// The folder that holds the probes of each learned rule.
pub const PROBES_ROOT: &str = ".adlc/review-evals/probes";
/// The branch prefix of a learn pull request. Only one such pull request is open at a time.
pub const BRANCH_PREFIX: &str = "adlc-learn/";
/// The label of a learn pull request.
pub const LABEL: &str = "adlc-learn";
/// Distinct people who approved a run's pull request before the run counts.
pub const MIN_APPROVERS: usize = 2;
/// Learnings in one pull request.
pub const MAX_LEARNINGS: usize = 3;
/// Folders that make a category recur across the repository, for an AGENTS.md note.
pub const NOTE_MIN_BUCKETS: usize = 3;
/// Lines of the learned section of AGENTS.md, markers included.
pub const MAX_SECTION_LINES: usize = 40;
/// Caps on generated text, in bytes and lines.
pub const MAX_RULE_BYTES: usize = 1200;
pub const MAX_RULE_LINES: usize = 12;
pub const MAX_NOTE_BYTES: usize = 300;
pub const MAX_PROBE_BYTES: usize = 2048;
pub const MAX_LINT_BYTES: usize = 8 * 1024;
pub const MAX_BODY_BYTES: usize = 16 * 1024;
/// Evidence references that one ledger line keeps.
pub const MAX_EVIDENCE: usize = 50;
/// The scope of an AGENTS.md note: the whole repository.
pub const ANY_SCOPE: &str = "*";
/// The folder of learned agent skills. Claude Code reads project skills here, and OpenCode
/// reads the same Claude-compatible path, so one file serves both.
pub const SKILLS_ROOT: &str = ".claude/skills";
/// Caps on a learned skill file.
pub const MAX_SKILL_BYTES: usize = 1500;
pub const MAX_SKILL_LINES: usize = 20;

/// The form of a learning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Form {
    /// A rule in the nested `REVIEW.md` of a folder, with probe diffs.
    ReviewRule,
    /// A note in the learned section of the root `AGENTS.md`.
    AgentsNote,
    /// An `adlc-lint` block in the nested `REVIEW.md` of a folder: a built-in advice rule that
    /// runs as an error at static checks.
    LintRule,
    /// An agent skill, `.claude/skills/<id>/SKILL.md`: a test-first procedure for a folder
    /// where mutants of one mutation rule keep surviving.
    Skill,
}

impl Form {
    /// The fingerprint kind that the form learns from.
    pub fn kind(self) -> Kind {
        match self {
            Self::Skill => Kind::MutationSurvivor,
            Self::ReviewRule | Self::AgentsNote | Self::LintRule => Kind::Review,
        }
    }
}

/// A reference to the evidence of one run. Never a quote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvidenceRef {
    pub ticket: String,
    pub certificate: String,
}

/// The recurrence before the learning: recurring runs among the runs of the window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Baseline {
    pub recurring_runs: usize,
    pub window_runs: usize,
}

/// The window that the learning came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerWindow {
    pub days: u64,
    pub runs: usize,
    pub base: String,
}

/// One line of `learnings/ledger.jsonl`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Learning {
    pub schema: String,
    pub id: String,
    pub fingerprint: String,
    /// The fingerprint check: the built-in advice rule of a lint rule. Absent when the
    /// fingerprint has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    pub form: Form,
    pub category: String,
    pub scope: String,
    pub target: String,
    pub probes: Option<String>,
    pub evidence: Vec<EvidenceRef>,
    pub baseline: Baseline,
    pub window: LedgerWindow,
    pub input_digest: String,
}

/// The learning id of a fingerprint id: `learn-` and its 16 hex digits.
pub fn learning_id(fingerprint: &str) -> String {
    format!(
        "learn-{}",
        fingerprint.strip_prefix("fp:").unwrap_or(fingerprint)
    )
}

/// The file that a rule or a note adds to. A skill's file depends on its id: see
/// [`target_of`]. For a skill, this is the folder that holds every learned skill.
pub fn target(form: Form, scope: &str) -> String {
    match form {
        Form::ReviewRule | Form::LintRule if scope == "." => "REVIEW.md".into(),
        Form::ReviewRule | Form::LintRule => format!("{scope}/REVIEW.md"),
        Form::AgentsNote => "AGENTS.md".into(),
        Form::Skill => SKILLS_ROOT.into(),
    }
}

/// The file of a learned skill: its folder has the learning id as its name, as both harnesses
/// require of a skill's `name`.
pub fn skill_file(id: &str) -> String {
    format!("{SKILLS_ROOT}/{id}/SKILL.md")
}

/// The file that the learning `id` adds to or creates, for every form.
pub fn target_of(form: Form, scope: &str, id: &str) -> String {
    match form {
        Form::Skill => skill_file(id),
        _ => target(form, scope),
    }
}

/// The probe folder of a learned rule.
pub fn probe_dir(id: &str) -> String {
    format!("{PROBES_ROOT}/{id}")
}

impl Learning {
    /// The reason the ledger line breaks the schema, or `None` when it is valid.
    pub fn problem(&self) -> Option<&'static str> {
        if self.schema != LEDGER_SCHEMA {
            return Some("schema");
        }
        if !sanitize::category_ok(&self.category) {
            return Some("category");
        }
        let scope_ok = match self.form {
            Form::ReviewRule | Form::LintRule | Form::Skill => sanitize::bucket_ok(&self.scope),
            Form::AgentsNote => self.scope == ANY_SCOPE,
        };
        if !scope_ok {
            return Some("scope");
        }
        let check_ok = match (self.form, self.check.as_deref()) {
            (Form::AgentsNote | Form::Skill, check) => check.is_none(),
            (Form::LintRule, check) => check.is_some_and(sanitize::check_ok),
            (Form::ReviewRule, check) => check.is_none_or(sanitize::check_ok),
        };
        if !check_ok {
            return Some("check");
        }
        let fingerprint = fingerprint_id(
            self.form.kind(),
            &self.category,
            &self.scope,
            self.check.as_deref(),
        );
        if self.fingerprint != fingerprint {
            return Some("fingerprint");
        }
        if self.id != learning_id(&self.fingerprint) {
            return Some("id");
        }
        if self.target != target_of(self.form, &self.scope, &self.id) {
            return Some("target");
        }
        let probes = (self.form == Form::ReviewRule).then(|| probe_dir(&self.id));
        if self.probes != probes {
            return Some("probes");
        }
        if self.evidence.is_empty()
            || self.evidence.len() > MAX_EVIDENCE
            || self.evidence.iter().any(|reference| {
                !super::field_ok(&reference.ticket)
                    || !adlc_evidence::object_id(&reference.certificate)
            })
        {
            return Some("evidence");
        }
        if self.baseline.recurring_runs == 0
            || self.baseline.recurring_runs > self.baseline.window_runs
        {
            return Some("baseline");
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

/// A run with the number of distinct people who approved its pull request.
#[derive(Clone, Debug)]
pub struct ApprovedRun {
    pub run: RunInput,
    pub approvers: usize,
}

/// A cluster that may become a learning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub form: Form,
    pub fingerprint: String,
    /// The fingerprint check of a rule. Always `None` for a note.
    pub check: Option<String>,
    pub category: String,
    /// The bucket of a rule, or `*` for a note.
    pub scope: String,
    /// Indexes of the recurring runs.
    pub runs: BTreeSet<usize>,
    pub tickets: usize,
    pub severity: Option<Severity>,
    /// The buckets where the category recurred.
    pub buckets: BTreeSet<String>,
}

/// The clusters that may become learnings. A run counts only when 2 or more distinct people
/// approved it, and only its confirmed review fingerprints and its mutation survivors count.
/// A rule whose fingerprint check names a learnable built-in advice rule is a lint rule; other
/// rules are review rules. A mutation-survivor cluster is a skill. Lint rules come first, then
/// review rules, then notes, then skills; most runs first, then by fingerprint.
pub fn candidates(runs: &[ApprovedRun]) -> Vec<Candidate> {
    #[derive(Default)]
    struct Group {
        runs: BTreeSet<usize>,
        severity: Option<Severity>,
        buckets: BTreeSet<String>,
        category: String,
        bucket: String,
        check: Option<String>,
    }
    let mut rules: BTreeMap<String, Group> = BTreeMap::new();
    let mut notes: BTreeMap<String, Group> = BTreeMap::new();
    let mut skills: BTreeMap<String, Group> = BTreeMap::new();
    for (at, approved) in runs.iter().enumerate() {
        if approved.approvers < MIN_APPROVERS {
            continue;
        }
        let survived = approved
            .run
            .fingerprints
            .iter()
            .filter(|fp| fp.kind == Kind::MutationSurvivor && fp.outcome == Outcome::Survived);
        for fp in survived {
            let group = skills.entry(fp.id.clone()).or_default();
            group.runs.insert(at);
            group.buckets.insert(fp.bucket.clone());
            group.category.clone_from(&fp.category);
            group.bucket.clone_from(&fp.bucket);
        }
        let confirmed = approved
            .run
            .fingerprints
            .iter()
            .filter(|fp| fp.kind == Kind::Review && fp.outcome == Outcome::Confirmed);
        for fp in confirmed {
            for (groups, key, bucket, check) in [
                (
                    &mut rules,
                    fp.id.clone(),
                    fp.bucket.clone(),
                    fp.check.clone(),
                ),
                (&mut notes, fp.category.clone(), ANY_SCOPE.to_string(), None),
            ] {
                let group = groups.entry(key).or_default();
                group.runs.insert(at);
                group.severity = group.severity.max(fp.severity);
                group.buckets.insert(fp.bucket.clone());
                group.category.clone_from(&fp.category);
                group.bucket = bucket;
                group.check = check;
            }
        }
    }
    let mut out = Vec::new();
    for (form, groups) in [
        (Form::ReviewRule, rules),
        (Form::AgentsNote, notes),
        (Form::Skill, skills),
    ] {
        let mut found = Vec::new();
        for group in groups.into_values() {
            let tickets = group
                .runs
                .iter()
                .map(|at| runs[*at].run.issue.as_str())
                .collect::<BTreeSet<_>>()
                .len();
            let threshold = if group.severity >= Some(Severity::High) {
                super::HIGH_RUN_THRESHOLD
            } else {
                super::RUN_THRESHOLD
            };
            if group.runs.len() < threshold || tickets < super::TICKET_THRESHOLD {
                continue;
            }
            if form == Form::AgentsNote && group.buckets.len() < NOTE_MIN_BUCKETS {
                continue;
            }
            let form = match group.check.as_deref() {
                Some(check) if adlc_packs::learned_lint::learnable(check) => Form::LintRule,
                _ => form,
            };
            found.push(Candidate {
                form,
                fingerprint: fingerprint_id(
                    form.kind(),
                    &group.category,
                    &group.bucket,
                    group.check.as_deref(),
                ),
                check: group.check,
                category: group.category,
                scope: group.bucket,
                runs: group.runs,
                tickets,
                severity: group.severity,
                buckets: group.buckets,
            });
        }
        found.sort_by(|a, b| {
            (a.form != Form::LintRule)
                .cmp(&(b.form != Form::LintRule))
                .then_with(|| b.runs.len().cmp(&a.runs.len()))
                .then_with(|| a.fingerprint.cmp(&b.fingerprint))
        });
        out.extend(found);
    }
    out
}

/// The check sentence of a learned rule. Fixed text for each built-in reviewer.
fn check_sentence(category: &str) -> String {
    match category {
        "security" => "Check that input from outside the process is validated, and that no query, path or process argument is built from it by joining strings.".into(),
        "correctness" => "Check edge cases: empty input, bounds, off-by-one limits, error paths and changed return values.".into(),
        "tests" => "Check that each changed behavior has a test that fails without the change, and that no assertion is removed or weakened.".into(),
        "accessibility" => "Check names, keyboard access, focus order and text alternatives of each changed interface element.".into(),
        other => format!("Check each change here against the rules of the `{other}` reviewer with extra care."),
    }
}

pub(crate) fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// The REVIEW.md section of a learned rule.
pub fn rule_text(candidate: &Candidate) -> String {
    let id = learning_id(&candidate.fingerprint);
    let scope = if candidate.scope == "." {
        "every file in the repository.".to_string()
    } else {
        format!("files under `{}/`.", candidate.scope)
    };
    format!(
        "## Learned rule `{id}`\n\n- Scope: {scope}\n- Source: reviewers confirmed `{}` findings here in {} across {}.\n- {}\n- Probes: `{}/`.\n",
        candidate.category,
        plural(candidate.runs.len(), "merged run", "merged runs"),
        plural(candidate.tickets, "ticket", "tickets"),
        check_sentence(&candidate.category),
        probe_dir(&id),
    )
}

/// The REVIEW.md section of a learned lint rule: its prose, and the `adlc-lint` block of the
/// built-in advice rule that the fingerprint check names. `None` when the check is not
/// learnable.
pub fn lint_text(candidate: &Candidate) -> Option<(String, String)> {
    let id = learning_id(&candidate.fingerprint);
    let check = candidate.check.as_deref()?;
    let block = adlc_packs::learned_lint::block(check, &id)?;
    let scope = if candidate.scope == "." {
        "every file in the repository.".to_string()
    } else {
        format!("files under `{}/`.", candidate.scope)
    };
    let prose = format!(
        "## Learned lint rule `{id}`\n\n- Scope: {scope}\n- Source: reviewers confirmed `{}` findings next to `{check}` advice here in {} across {}.\n- The block below raises that built-in advice rule to an error, for this folder only.\n- Merging this section makes the rule blocking: from the base of a later run, each finding of the rule refuses static checks.\n",
        candidate.category,
        plural(candidate.runs.len(), "merged run", "merged runs"),
        plural(candidate.tickets, "ticket", "tickets"),
    );
    Some((prose, block))
}

/// The AGENTS.md line of a learned note.
pub fn note_text(candidate: &Candidate) -> String {
    let id = learning_id(&candidate.fingerprint);
    let shown: Vec<_> = candidate
        .buckets
        .iter()
        .take(3)
        .map(|bucket| format!("`{bucket}`"))
        .collect();
    let more = candidate.buckets.len().saturating_sub(shown.len());
    let folders = if more == 0 {
        shown.join(", ")
    } else {
        format!(
            "{} and {}",
            shown.join(", "),
            plural(more, "more folder", "more folders")
        )
    };
    format!(
        "- `{id}`: reviewers confirmed `{}` findings in {}, in {folders}. Before you finish a change, check it for `{}` problems.",
        candidate.category,
        plural(candidate.runs.len(), "merged run", "merged runs"),
        candidate.category,
    )
}

/// The `SKILL.md` of a learned skill. The frontmatter holds only `name` and `description`, the
/// fields that both Claude Code and OpenCode read. The name is the learning id, which is also
/// the folder name. The text comes from this template, the mutation rule id, the bucket and
/// counts only.
pub fn skill_text(candidate: &Candidate) -> String {
    let id = learning_id(&candidate.fingerprint);
    let rule = &candidate.category;
    let (place, scope) = if candidate.scope == "." {
        (
            "in this repository".to_string(),
            "every file in the repository.".to_string(),
        )
    } else {
        (
            format!("under `{}/`", candidate.scope),
            format!("files under `{}/`.", candidate.scope),
        )
    };
    format!(
        "---\nname: {id}\ndescription: Use when you change code {place}. Tests there often miss `{rule}` mutants, so this skill adds tests that catch them.\n---\n\n# Learned skill `{id}`\n\n- Scope: {scope}\n- Source: mutation testing found surviving `{rule}` mutants here in {} across {}.\n\nBefore you finish a change in this scope:\n\n1. Find each changed line where the `{rule}` mutation applies.\n2. Write a test that passes with the change and fails when that mutation is made to the line.\n3. Run the tests of the folder and check that the new tests pass.\n",
        plural(candidate.runs.len(), "merged run", "merged runs"),
        plural(candidate.tickets, "ticket", "tickets"),
    )
}

/// The probe file contents: one that breaks the rule and one clean. The probes are
/// language-neutral pseudo-code, so the core holds no language-specific code.
fn probe_source(category: &str) -> (&'static str, &'static str) {
    match category {
        "accessibility" => (
            "button(icon: \"close\")\n",
            "button(icon: \"close\", label: \"Close\")\n",
        ),
        "security" => (
            "function find_user(db, name):\n    return db.query(\"SELECT * FROM users WHERE name = '\" + name + \"'\")\n",
            "function find_user(db, name):\n    return db.query(\"SELECT * FROM users WHERE name = ?\", [name])\n",
        ),
        "tests" => (
            "test \"parses empty input\":\n    parse(\"\")\n",
            "test \"parses empty input\":\n    expect parse(\"\") == []\n",
        ),
        _ => (
            "function last(items):\n    return items[length(items)]\n",
            "function last(items):\n    if length(items) == 0:\n        return 0\n    return items[length(items) - 1]\n",
        ),
    }
}

/// A unified diff that adds one new file.
fn new_file_diff(path: &str, source: &str) -> String {
    let lines: Vec<_> = source.lines().collect();
    let mut diff = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{} @@\n",
        lines.len()
    );
    for line in lines {
        diff.push('+');
        diff.push_str(line);
        diff.push('\n');
    }
    diff
}

/// The probe files of a learned rule: `probe.json`, `trips.diff` and `clean.diff`.
pub fn probes(candidate: &Candidate) -> Vec<(String, String)> {
    let id = learning_id(&candidate.fingerprint);
    let (trips, clean) = probe_source(&candidate.category);
    let name = format!(
        "learn_probe_{}.txt",
        &id["learn-".len().."learn-".len() + 8]
    );
    let path = if candidate.scope == "." {
        name
    } else {
        format!("{}/{name}", candidate.scope)
    };
    let dir = probe_dir(&id);
    let description = json!({
        "schema": PROBE_SCHEMA,
        "rule": id,
        "rules": target(Form::ReviewRule, &candidate.scope),
        "trips": {"diff": "trips.diff", "expect": "flagged"},
        "clean": {"diff": "clean.diff", "expect": "clean"},
    });
    vec![
        (
            format!("{dir}/probe.json"),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&description).expect("JSON")
            ),
        ),
        (format!("{dir}/trips.diff"), new_file_diff(&path, trips)),
        (format!("{dir}/clean.diff"), new_file_diff(&path, clean)),
    ]
}

/// Whether `new` keeps every line of `old`, in order, and only adds lines.
pub fn additive(old: &str, new: &str) -> bool {
    let mut kept = old.lines();
    let mut next = kept.next();
    for line in new.lines() {
        if next == Some(line) {
            next = kept.next();
        }
    }
    next.is_none() && new.lines().count() > old.lines().count()
}

/// Appends a block after the existing text, with one blank line between them.
fn append_block(old: &str, block: &str) -> String {
    if old.trim().is_empty() {
        return block.to_string();
    }
    let mut text = old.trim_end_matches('\n').to_string();
    text.push_str("\n\n");
    text.push_str(block);
    text
}

/// The learned section of AGENTS.md after it adds `notes`, or why it cannot.
pub fn add_notes(old: &str, notes: &[String]) -> Result<String, &'static str> {
    let Some(start) = old.find(SECTION_START) else {
        let mut section = format!("{SECTION_START}\n## Learned notes\n\n");
        for note in notes {
            section.push_str(note);
            section.push('\n');
        }
        section.push_str(SECTION_END);
        section.push('\n');
        if section.lines().count() > MAX_SECTION_LINES {
            return Err("agents-section-full");
        }
        return Ok(append_block(old, &section));
    };
    let Some(end) = old[start..].find(SECTION_END).map(|at| start + at) else {
        return Err("agents-section-misplaced");
    };
    let after = &old[end + SECTION_END.len()..];
    if !after.trim().is_empty() || old[end + 1..].contains(SECTION_START) {
        return Err("agents-section-misplaced");
    }
    let lines = old[start..end].lines().count() + 1 + notes.len();
    if lines > MAX_SECTION_LINES {
        return Err("agents-section-full");
    }
    let mut head = old[..end].to_string();
    if !head.ends_with('\n') {
        head.push('\n');
    }
    for note in notes {
        head.push_str(note);
        head.push('\n');
    }
    head.push_str(SECTION_END);
    head.push('\n');
    Ok(head)
}

/// What the host must do for `learn propose`.
pub trait Host {
    /// The distinct people, other than its author, whose latest review approved the merged
    /// pull request that holds `commit`. `None` when no merged pull request holds it.
    fn approvers(&self, commit: &str) -> Result<Option<BTreeSet<String>>, Refusal>;
    /// The approvers of the merged pull request that brought `merge`, a default branch commit,
    /// to the default branch, when that pull request's head commit is `commit`. A squash or
    /// rebase merge keeps no merged pull request for `commit` itself. `None` when no such pull
    /// request is found.
    fn approvers_by_merge(
        &self,
        commit: &str,
        merge: &str,
    ) -> Result<Option<BTreeSet<String>>, Refusal> {
        let _ = (commit, merge);
        Ok(None)
    }
    /// The numbers of open pull requests whose head branch starts with `adlc-learn/`.
    fn open_learn_pulls(&self) -> Result<Vec<u64>, Refusal>;
    /// Closed pull requests whose head branch starts with `adlc-learn/`, the newest first.
    fn closed_learn_pulls(&self) -> Result<Vec<ClosedPull>, Refusal> {
        Ok(Vec::new())
    }
    /// Deletes the branch `branch` of this repository when it still points at `head`.
    fn delete_branch(&self, branch: &str, head: &str) -> Result<(), Refusal> {
        let _ = (branch, head);
        Ok(())
    }
    /// Writes `files` on a new branch from `base` and opens a pull request. Returns its number
    /// and web address.
    fn open_pull(&self, draft: &Draft) -> Result<(u64, String), Refusal>;
}

/// A closed pull request, as the host returns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedPull {
    pub number: u64,
    /// The head branch name.
    pub branch: String,
    /// The head commit.
    pub head: String,
    /// Whether the head branch is in this repository, not in a fork.
    pub same_repository: bool,
    pub merged: bool,
}

/// The head branches of closed, unmerged learn pull requests in this repository, with their
/// head commits. Nothing merges or reviews them any more, so the job deletes them.
pub fn stale_learn_branches(closed: &[ClosedPull]) -> Vec<(String, String)> {
    let mut seen = BTreeSet::new();
    closed
        .iter()
        .filter(|pull| {
            pull.same_repository
                && !pull.merged
                && pull.branch.starts_with(BRANCH_PREFIX)
                && pull.branch.len() > BRANCH_PREFIX.len()
                && pull
                    .branch
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
                && !pull.branch.contains("..")
                && sha_ok(&pull.head)
        })
        // A newer closed pull request of the same branch decides: only the first counts.
        .filter(|pull| seen.insert(pull.branch.clone()))
        .map(|pull| (pull.branch.clone(), pull.head.clone()))
        .collect()
}

/// Deletes the head branch of each closed, unmerged learn pull request of this repository.
/// The cleanup is best effort: a failure leaves the branch for a person, and the job goes on.
pub(crate) fn prune_learn_branches(host: &dyn Host) {
    let Ok(closed) = host.closed_learn_pulls() else {
        return;
    };
    for (branch, head) in stale_learn_branches(&closed) {
        let _ = host.delete_branch(&branch, &head);
    }
}

/// The default branch commit that added the run's `ticket.json`, as a squash or rebase merge
/// does. `None` when the default branch does not hold the file.
pub(crate) fn ticket_merge_commit(top: &Path, base: &str, ticket: &str) -> Option<String> {
    let path = format!(".adlc/changes/{ticket}/ticket.json");
    let listing = crate::git::git(
        top,
        &[
            "--literal-pathspecs",
            "log",
            "--first-parent",
            "--diff-filter=A",
            "--format=%H",
            base,
            "--",
            &path,
        ],
    )
    .ok()?;
    // The newest commit that added it, for a ticket file that was removed and added again.
    listing
        .lines()
        .map(str::trim)
        .find(|sha| sha_ok(sha))
        .map(str::to_string)
}

/// A pull request to open.
#[derive(Clone, Debug, Serialize)]
pub struct Draft {
    /// The default branch name, such as `main`.
    pub base_branch: String,
    /// The default branch commit.
    pub base: String,
    pub branch: String,
    pub title: String,
    pub body: String,
    pub message: String,
    /// Each file's path and full new contents.
    pub files: Vec<(String, String)>,
    /// The files that the pull request deletes. Only a retire pull request deletes files.
    pub deleted: Vec<String>,
}

/// The options of `learn propose`.
#[derive(Clone, Debug)]
pub struct Options {
    pub window: Window,
    pub open_pr: bool,
    /// A new file outside the working tree that receives the learn statement.
    pub statement: Option<PathBuf>,
}

fn statement_refusal(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "learn-statement",
        message,
        "Pass --statement a new file outside the working tree, such as one under $RUNNER_TEMP, then run adlc-next learn propose again.",
    )
}

/// Writes the stored statement to a new file outside the working tree. The local checkout
/// never changes.
pub(crate) fn write_statement(top: &Path, path: &Path, stored: &str) -> Result<(), Refusal> {
    use std::io::Write as _;
    let absolute = std::env::current_dir()
        .map_err(|e| statement_refusal(format!("Cannot read the working folder: {e}.")))?
        .join(path);
    let parent = absolute
        .parent()
        .and_then(|parent| parent.canonicalize().ok())
        .ok_or_else(|| {
            statement_refusal(format!("The folder of {} does not exist.", path.display()))
        })?;
    let top = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
    if parent.starts_with(&top) {
        return Err(statement_refusal(format!(
            "{} is inside the working tree. The learn statement never changes the checkout.",
            path.display()
        )));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&absolute)
        .map_err(|e| statement_refusal(format!("Cannot create {}: {e}.", path.display())))?;
    file.write_all(stored.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|e| statement_refusal(format!("Cannot write {}: {e}.", path.display())))
}

/// Why `--open-pr` and `--statement` refuse here: an agent harness is in this shell, or a run
/// of this repository is open. These forms write the learn proposal and its statement, which
/// the CI job writes outside any run, so an agent cannot write its own rules.
pub fn agent_refusal(cwd: &Path, env: impl Fn(&str) -> Option<String>) -> Option<Refusal> {
    let harness = crate::doctor::harness_in_use(&env) != crate::doctor::HarnessInUse::None;
    let open_run = crate::git::discover(cwd)
        .is_ok_and(|repo| !crate::state::open_runs(&repo.common_dir).is_empty());
    (harness || open_run).then(|| {
        Refusal::new(
            "learn-in-run",
            if harness {
                "learn propose with --open-pr or --statement runs outside an agent harness."
            } else {
                "learn propose with --open-pr or --statement runs while no run is open."
            },
            "Run a dry run (adlc-next learn propose) to see the proposal. The learn job in CI opens the pull request.",
        )
        .for_owner()
    })
}

pub(crate) fn host_refusal(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "learn-host",
        message,
        "Set GH_TOKEN or GITHUB_TOKEN to a token that can read pull requests (and write contents, pull requests and issue labels for --open-pr), or run `gh auth login`, then run adlc-next learn propose again.",
    )
}

/// A file of the base commit: `Ok(None)` when it is absent, an error when the path is not a
/// regular file or cannot be read.
pub(crate) fn base_file(
    top: &Path,
    base: &str,
    path: &str,
) -> Result<Option<String>, &'static str> {
    let listing = crate::git::git_read(top, &["ls-tree", "-z", base, "--", path])
        .map_err(|_| "base-unreadable")?;
    let Some(entry) = listing.split('\0').find(|entry| !entry.is_empty()) else {
        return Ok(None);
    };
    let (meta, name) = entry.split_once('\t').ok_or("base-unreadable")?;
    if name != path {
        return Ok(None);
    }
    let mut fields = meta.split(' ');
    let (Some(mode), Some("blob"), Some(object)) = (fields.next(), fields.next(), fields.next())
    else {
        return Err("target-not-file");
    };
    if !["100644", "100755"].contains(&mode) {
        return Err("target-not-file");
    }
    crate::git::git_read(top, &["cat-file", "blob", object])
        .map(Some)
        .map_err(|_| "base-unreadable")
}

/// Whether `bucket` is a real folder of the base commit, not a file or a symlink.
pub(crate) fn base_folder(top: &Path, base: &str, bucket: &str) -> bool {
    if bucket == "." {
        return true;
    }
    crate::git::git(top, &["ls-tree", "-z", base, "--", bucket]).is_ok_and(|listing| {
        listing.split('\0').any(|entry| {
            entry.split_once('\t').is_some_and(|(meta, name)| {
                name == bucket && meta.split(' ').nth(1) == Some("tree")
            })
        })
    })
}

pub(crate) fn ledger_refusal(line: usize, why: &str) -> Refusal {
    Refusal::new(
        "learn-ledger",
        format!(
            "{LEDGER_PATH} line {line} on the default branch is not a valid ledger line ({why})."
        ),
        "Repair or remove that line in a reviewed pull request, then run the adlc-next command again.",
    )
}

/// Reads and checks the base ledger: the learnings that no `retired` line retires.
fn read_ledger(text: &str) -> Result<Vec<Learning>, Refusal> {
    Ok(super::retire::parse_ledger(text)?.active())
}

/// The ledger text of a commit, or `None` when the commit has no ledger.
pub(crate) fn base_ledger_text(top: &Path, base: &str) -> Result<Option<String>, Refusal> {
    base_file(top, base, LEDGER_PATH).map_err(|why| ledger_refusal(0, why))
}

/// The checked ledger of the default branch commit. No ledger is an empty ledger.
pub(crate) fn base_ledger(top: &Path, base: &str) -> Result<Vec<Learning>, Refusal> {
    read_ledger(&base_ledger_text(top, base)?.unwrap_or_default())
}

fn skip(candidate: &Candidate, reason: &str) -> Value {
    json!({
        "fingerprint": candidate.fingerprint,
        "form": candidate.form,
        "category": candidate.category,
        "scope": candidate.scope,
        "reason": reason,
    })
}

/// The base branch name of the default branch reference.
pub(crate) fn base_branch(top: &Path, base_ref: &str) -> Option<String> {
    let full = if base_ref == "refs/remotes/origin/HEAD" {
        crate::git::git(top, &["symbolic-ref", "--quiet", base_ref])
            .ok()?
            .trim()
            .to_string()
    } else {
        base_ref.to_string()
    };
    let name = full.strip_prefix("refs/remotes/origin/")?;
    (!name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b)))
    .then(|| name.to_string())
}

/// Proposes learnings from the window. A dry run writes nothing; `open_pr` opens one pull
/// request through the host.
pub fn propose(cwd: &Path, options: Options, host: &dyn Host) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let top = &repo.top;
    let window = options.window;
    let gathered = gather(top, window, &|| super::identity_host(top))?;
    let base = gathered.base.clone();
    if options.open_pr {
        let open = host.open_learn_pulls()?;
        if !open.is_empty() {
            return Err(Refusal::new(
                "learn-pr-open",
                format!(
                    "A learn pull request is already open: #{}. Only one is open at a time.",
                    open[0]
                ),
                "Merge or close the open learn pull request, then run adlc-next learn propose --open-pr again.",
            ));
        }
        prune_learn_branches(host);
    }

    // Only runs that 2 or more distinct people approved count.
    let mut approved = Vec::new();
    let mut not_approved = 0;
    // A run whose lookup fails does not count, and the reply counts it in `lookupFailed`, not
    // in `notApproved`. A dry run still shows what the rest would propose. When every lookup
    // fails, the host itself failed, and the proposal refuses. With `--open-pr`, any failed
    // lookup refuses, so no pull request opens from part of the evidence.
    let mut answered = 0;
    let mut lookup_failed = 0;
    let mut failed = None;
    for (run, subject) in &gathered.runs {
        // Only a run with a confirmed review finding or a surviving mutant can count, so only
        // it asks the host.
        let confirmed = run.fingerprints.iter().any(|fp| {
            (fp.kind == Kind::Review && fp.outcome == Outcome::Confirmed)
                || (fp.kind == Kind::MutationSurvivor && fp.outcome == Outcome::Survived)
        });
        let approvers = if confirmed {
            let lookup = || -> Result<Option<BTreeSet<String>>, Refusal> {
                let mut found = host.approvers(subject)?;
                // A squash or rebase merge keeps no pull request for the certified commit. The
                // default branch commit that added the run's ticket file finds it instead.
                if found.is_none()
                    && let Some(merge) = ticket_merge_commit(top, &base, &run.ticket)
                {
                    found = host.approvers_by_merge(subject, &merge)?;
                }
                Ok(found)
            };
            match lookup() {
                Ok(found) => {
                    answered += 1;
                    Some(found.map_or(0, |set| set.len()))
                }
                Err(refusal) => {
                    lookup_failed += 1;
                    failed.get_or_insert(refusal);
                    None
                }
            }
        } else {
            Some(0)
        };
        if confirmed && approvers.is_some_and(|count| count < MIN_APPROVERS) {
            not_approved += 1;
        }
        let approvers = approvers.unwrap_or(0);
        approved.push(ApprovedRun {
            run: run.clone(),
            approvers,
        });
    }
    if let Some(refusal) = failed {
        if answered == 0 {
            return Err(refusal);
        }
        if options.open_pr {
            return Err(Refusal::new(
                "learn-host",
                format!(
                    "The approver lookup failed for {} of the window, so no pull request was opened. {}",
                    plural(lookup_failed, "run", "runs"),
                    refusal.message
                ),
                "Check that the token can read pull requests and reviews, then run adlc-next learn propose --open-pr again. A dry run counts the failed lookups in runs.lookupFailed.",
            ));
        }
    }
    let counted: Vec<_> = approved
        .iter()
        .filter(|run| run.approvers >= MIN_APPROVERS)
        .collect();
    let mut certificates: Vec<_> = counted
        .iter()
        .map(|run| run.run.certificate.as_str())
        .collect();
    certificates.sort_unstable();
    let input_digest = adlc_evidence::sha256(
        json!({"base": base, "days": window.days, "runs": window.runs, "certificates": certificates})
            .to_string()
            .as_bytes(),
    );

    let base_ledger = base_file(top, &base, LEDGER_PATH).map_err(|why| ledger_refusal(0, why))?;
    let ledger_text = base_ledger.clone().unwrap_or_default();
    let ledger = super::retire::parse_ledger(&ledger_text)?;
    let active = ledger.active();
    let learned: BTreeSet<_> = active.iter().map(|l| l.fingerprint.as_str()).collect();

    // The new contents of each touched file, from the base.
    let mut files: BTreeMap<String, (Option<String>, String)> = BTreeMap::new();
    let mut learnings = Vec::new();
    let mut notes = Vec::new();
    let mut skipped = Vec::new();
    for candidate in candidates(&approved) {
        // A retired learning is never proposed again by the job. A person may add it back by
        // hand, after its `retired` line, and then it counts as learned.
        if ledger.is_retired(&candidate.fingerprint) {
            skipped.push(skip(&candidate, "retired"));
            continue;
        }
        if learned.contains(candidate.fingerprint.as_str()) {
            skipped.push(skip(&candidate, "already-learned"));
            continue;
        }
        let field_ok = sanitize::category_ok(&candidate.category)
            && (candidate.form == Form::AgentsNote || sanitize::bucket_ok(&candidate.scope))
            && candidate.buckets.iter().all(|b| sanitize::bucket_ok(b));
        if !field_ok {
            skipped.push(skip(&candidate, Reject::Field.code()));
            continue;
        }
        if learnings.len() >= MAX_LEARNINGS {
            skipped.push(skip(&candidate, "over-limit"));
            continue;
        }
        let id = learning_id(&candidate.fingerprint);
        let file = target_of(candidate.form, &candidate.scope, &id);
        let mut added = Vec::new();
        let outcome: Result<(), String> = (|| {
            if candidate.form != Form::AgentsNote && !base_folder(top, &base, &candidate.scope) {
                return Err("unknown-scope".into());
            }
            let current = match files.get(&file) {
                Some((_, text)) => Some(text.clone()),
                None => base_file(top, &base, &file).map_err(str::to_string)?,
            };
            if current.as_deref().is_some_and(|text| text.contains(&id)) {
                return Err("already-learned".into());
            }
            // A skill file is created, never changed: a person owns a file that is there.
            if candidate.form == Form::Skill && current.is_some() {
                return Err("skill-exists".into());
            }
            match candidate.form {
                Form::ReviewRule => {
                    let text = rule_text(&candidate);
                    if text.lines().count() > MAX_RULE_LINES {
                        return Err(Reject::Length.code().into());
                    }
                    sanitize::check(&text, Profile::Prose, MAX_RULE_BYTES)
                        .map_err(|r| r.code().to_string())?;
                    for (path, probe) in probes(&candidate) {
                        sanitize::check(&probe, Profile::Diff, MAX_PROBE_BYTES)
                            .map_err(|r| r.code().to_string())?;
                        if !matches!(base_file(top, &base, &path), Ok(None))
                            || files.contains_key(&path)
                        {
                            return Err("probe-exists".into());
                        }
                        added.push((path, None, probe));
                    }
                    let new = append_block(current.as_deref().unwrap_or_default(), &text);
                    added.push((file.clone(), current.clone(), new));
                }
                Form::LintRule => {
                    let (prose, block) = lint_text(&candidate).ok_or("lint-source")?;
                    if prose.lines().count() > MAX_RULE_LINES {
                        return Err(Reject::Length.code().into());
                    }
                    sanitize::check(&prose, Profile::Prose, MAX_RULE_BYTES)
                        .map_err(|r| r.code().to_string())?;
                    sanitize::check(&block, Profile::Lint, MAX_LINT_BYTES)
                        .map_err(|r| r.code().to_string())?;
                    adlc_packs::learned_lint::loads(&block, &candidate.scope)
                        .map_err(|_| "lint-load".to_string())?;
                    let text =
                        format!("{prose}\n```{}\n{block}```\n", adlc_packs::team_lint::BLOCK);
                    let new = append_block(current.as_deref().unwrap_or_default(), &text);
                    added.push((file.clone(), current.clone(), new));
                }
                Form::AgentsNote => {
                    let text = note_text(&candidate);
                    sanitize::check(&text, Profile::Prose, MAX_NOTE_BYTES)
                        .map_err(|r| r.code().to_string())?;
                    let mut with = notes.clone();
                    with.push(text.clone());
                    // A person decides whether a repository has an AGENTS.md.
                    let base_text = base_file(top, &base, &file)
                        .map_err(str::to_string)?
                        .ok_or("no-agents-file")?;
                    let new = add_notes(&base_text, &with).map_err(str::to_string)?;
                    sanitize::check(
                        &new[new.find(SECTION_START).unwrap_or(0)..],
                        Profile::Prose,
                        MAX_SECTION_LINES * MAX_NOTE_BYTES,
                    )
                    .map_err(|r| r.code().to_string())?;
                    added.push((file.clone(), Some(base_text), new));
                }
                Form::Skill => {
                    let text = skill_text(&candidate);
                    if text.lines().count() > MAX_SKILL_LINES {
                        return Err(Reject::Length.code().into());
                    }
                    sanitize::check(&text, Profile::Prose, MAX_SKILL_BYTES)
                        .map_err(|r| r.code().to_string())?;
                    added.push((file.clone(), None, text));
                }
            }
            for (_, old, new) in &added {
                if !additive(old.as_deref().unwrap_or_default(), new) {
                    return Err("not-additive".into());
                }
            }
            Ok(())
        })();
        if let Err(reason) = outcome {
            skipped.push(skip(&candidate, &reason));
            continue;
        }
        if candidate.form == Form::AgentsNote {
            notes.push(note_text(&candidate));
        }
        for (path, old, new) in added {
            let old = files.get(&path).map_or(old, |(old, _)| old.clone());
            files.insert(path, (old, new));
        }
        let evidence: Vec<_> = candidate
            .runs
            .iter()
            .take(MAX_EVIDENCE)
            .map(|at| EvidenceRef {
                ticket: approved[*at].run.ticket.clone(),
                certificate: approved[*at].run.certificate.clone(),
            })
            .collect();
        let entry = Learning {
            schema: LEDGER_SCHEMA.into(),
            id: id.clone(),
            fingerprint: candidate.fingerprint.clone(),
            check: candidate.check.clone(),
            form: candidate.form,
            category: candidate.category.clone(),
            scope: candidate.scope.clone(),
            target: file.clone(),
            probes: (candidate.form == Form::ReviewRule).then(|| probe_dir(&id)),
            evidence,
            baseline: Baseline {
                recurring_runs: candidate.runs.len(),
                window_runs: gathered.runs.len(),
            },
            window: LedgerWindow {
                days: window.days,
                runs: window.runs,
                base: base.clone(),
            },
            input_digest: input_digest.clone(),
        };
        if let Some(why) = entry.problem() {
            skipped.push(skip(&candidate, why));
            continue;
        }
        learnings.push((candidate, entry));
    }

    if !learnings.is_empty() {
        let mut ledger_new = ledger_text.clone();
        if !ledger_new.is_empty() && !ledger_new.ends_with('\n') {
            ledger_new.push('\n');
        }
        for (_, entry) in &learnings {
            ledger_new.push_str(&serde_json::to_string(entry).expect("ledger JSON"));
            ledger_new.push('\n');
        }
        let old = (!ledger_text.is_empty()).then(|| ledger_text.clone());
        files.insert(LEDGER_PATH.into(), (old, ledger_new));
    }
    for (path, (old, new)) in &files {
        if !additive(old.as_deref().unwrap_or_default(), new) {
            return Err(Refusal::new(
                "learn-not-additive",
                format!("The proposal would change or remove a line of {path}."),
                "Report this as a bug in adlc-next; learn propose only adds lines.",
            ));
        }
    }

    // The base commit in the branch name shows a stale proposal at a glance.
    let branch = format!(
        "{BRANCH_PREFIX}{}-{}",
        &base[..12],
        &input_digest["sha256:".len().."sha256:".len() + 8]
    );
    let skills = learnings
        .iter()
        .filter(|(_, entry)| entry.form == Form::Skill)
        .count();
    let source = match (skills, learnings.len() - skills) {
        (0, _) => "review evidence",
        (_, 0) => "mutation evidence",
        _ => "review and mutation evidence",
    };
    let title = format!(
        "chore(learn): propose {} from {source}",
        plural(learnings.len(), "learning", "learnings")
    );
    let body = pull_body(&learnings, &window, &base, &input_digest);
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

    let file_list: Vec<_> = files
        .iter()
        .map(|(path, (old, new))| {
            let (mode, added) = match old {
                None => ("create", new.clone()),
                Some(old) => ("add", diff_added(old, new)),
            };
            json!({"path": path, "mode": mode, "added": added})
        })
        .collect();
    let shown: Vec<_> = learnings
        .iter()
        .map(|(candidate, entry)| {
            json!({
                "id": entry.id,
                "form": entry.form,
                "fingerprint": entry.fingerprint,
                "check": entry.check,
                "category": entry.category,
                "scope": entry.scope,
                "target": entry.target,
                "probes": entry.probes,
                "runs": candidate.runs.len(),
                "tickets": candidate.tickets,
            })
        })
        .collect();
    let mut runs = gathered.counts();
    runs["notApproved"] = json!(not_approved);
    runs["lookupFailed"] = json!(lookup_failed);
    let mut reply = json!({
        "ok": true,
        "dryRun": !options.open_pr,
        "window": {"days": window.days, "runs": window.runs, "base": base},
        "runs": runs,
        "inputDigest": input_digest,
        "learnings": shown,
        "skipped": skipped,
        "files": file_list,
        "pullRequest": null,
        "opened": null,
    });
    let new_files: BTreeMap<String, String> = files
        .iter()
        .map(|(path, (_, new))| (path.clone(), new.clone()))
        .collect();
    let hashed: BTreeMap<String, Option<String>> = new_files
        .iter()
        .map(|(path, text)| (path.clone(), Some(text.clone())))
        .collect();
    let statement = super::ci::statement(&super::ci::Inputs {
        base: &base,
        days: window.days,
        runs: window.runs,
        ledger: base_ledger.as_deref(),
        certificates: gathered
            .runs
            .iter()
            .map(|(run, _)| run.certificate.as_str())
            .collect(),
        counted: counted.len(),
        input_digest: &input_digest,
        proposal: (!learnings.is_empty()).then_some((branch.as_str(), &hashed)),
    });
    let stored = super::ci::stored(&statement);
    reply["statement"] = statement;
    reply["statementDigest"] = json!(adlc_evidence::sha256(stored.as_bytes()));
    // The statement is written before the pull request opens, so a failed open still
    // leaves the record of what the job read.
    if let Some(path) = &options.statement {
        write_statement(top, path, &stored)?;
    }
    if learnings.is_empty() {
        return Ok(reply);
    }
    let base_branch = base_branch(top, gathered.base_ref).ok_or_else(|| {
        Refusal::new(
            "learn-no-base",
            "Cannot name the default branch for the pull request base.",
            "Run `git remote set-head origin --auto`, then run adlc-next learn propose again.",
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
        files: new_files.into_iter().collect(),
        deleted: vec![],
    };
    let (number, url) = host.open_pull(&draft)?;
    reply["opened"] = json!({"number": number, "url": url});
    Ok(reply)
}

/// The lines that `new` adds to `old`, joined.
fn diff_added(old: &str, new: &str) -> String {
    let mut kept = old.lines().peekable();
    let mut added = String::new();
    for line in new.lines() {
        if kept.peek() == Some(&line) {
            kept.next();
        } else {
            added.push_str(line);
            added.push('\n');
        }
    }
    added
}

/// The pull request body, from structured fields only.
fn pull_body(
    learnings: &[(Candidate, Learning)],
    window: &Window,
    base: &str,
    digest: &str,
) -> String {
    let mut body = String::from(
        "This pull request proposes learnings from recurring review findings and surviving mutants. A person reviews and merges it. Nothing applies until it merges, and it takes effect from the base of a later run.\n\n| Id | Form | Target | Category | Scope | Runs | Tickets |\n|---|---|---|---|---|---|---|\n",
    );
    for (candidate, entry) in learnings {
        body.push_str(&format!(
            "| `{}` | {} | `{}` | `{}` | {} | {} | {} |\n",
            entry.id,
            match entry.form {
                Form::ReviewRule => "review rule",
                Form::AgentsNote => "agents note",
                Form::LintRule => "lint rule",
                Form::Skill => "skill",
            },
            entry.target,
            entry.category,
            if entry.form == Form::AgentsNote {
                "whole repository".to_string()
            } else {
                format!("`{}`", entry.scope)
            },
            candidate.runs.len(),
            candidate.tickets,
        ));
    }
    body.push_str("\n## Evidence\n\nEach reference is a run's ticket and the commit of its certificate. Nothing is quoted.\n");
    for (_, entry) in learnings {
        body.push_str(&format!("\n`{}`:\n\n", entry.id));
        for reference in &entry.evidence {
            body.push_str(&format!(
                "- `{}` at `{}`\n",
                reference.ticket, reference.certificate
            ));
        }
    }
    body.push_str(&format!(
        "\n## Input\n\n- Window: {} days, {}.\n- Base: `{base}`.\n- Input digest: `{digest}`.\n- A run counts only when {MIN_APPROVERS} or more distinct people approved its pull request, and only confirmed findings count.\n",
        window.days,
        plural(window.runs, "run", "runs"),
    ));
    let skills = learnings.iter().any(|(_, entry)| entry.form == Form::Skill);
    if skills {
        body.push_str("- A skill learns from mutants that survived in runs that count, not from review findings.\n");
    }
    body.push_str("\n## Review checklist\n\n- [ ] Each rule's scope fits the folder.\n- [ ] Each probe in `trips.diff` breaks the rule, and each `clean.diff` does not.\n- [ ] Each lint rule fits its folder: its advice is worth an error there. Merging a lint rule makes it blocking: each of its findings refuses static checks in later runs.\n- [ ] Each note helps in every change that it names.\n");
    if skills {
        body.push_str("- [ ] Each skill's steps fit its folder, and its tests would catch the mutants it names.\n");
    }
    body.push_str("- [ ] Close this pull request if a learning does not help. Retiring a learning is a separate pull request.\n");
    body
}

/// One review of a pull request, as the host returns it.
#[derive(Clone, Debug)]
pub struct Review {
    pub login: String,
    /// The account type, such as `User` or `Bot`.
    pub kind: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `DISMISSED`, `COMMENTED` or `PENDING`.
    pub state: String,
}

/// The distinct people whose latest deciding review approved, other than the author.
/// Reviews are in time order. A comment does not change a decision. A bot never counts,
/// and a person who approved twice counts once.
pub fn approvers_of(author: &str, reviews: &[Review]) -> BTreeSet<String> {
    let author = author.to_ascii_lowercase();
    let mut latest: BTreeMap<String, bool> = BTreeMap::new();
    for review in reviews {
        if review.kind != "User"
            || !["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].contains(&review.state.as_str())
        {
            continue;
        }
        latest.insert(
            review.login.to_ascii_lowercase(),
            review.state == "APPROVED",
        );
    }
    latest
        .into_iter()
        .filter(|(login, approved)| *approved && *login != author)
        .map(|(login, _)| login)
        .collect()
}

/// Whether an open pull request comes from a learn branch of this repository. A fork can
/// name its head branch with the learn prefix; that branch is not one the job wrote.
fn own_learn_branch(pull: &Value, repository: &str) -> bool {
    pull["head"]["ref"]
        .as_str()
        .is_some_and(|name| name.starts_with(BRANCH_PREFIX))
        && pull["head"]["repo"]["full_name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(repository))
}

/// The GitHub host of `learn propose`.
pub struct GitHubHost(pub adlc_evidence::GitHub);

impl GitHubHost {
    /// Connects with GH_TOKEN, GITHUB_TOKEN or `gh auth token`.
    pub fn from_env(top: &Path) -> Result<Self, Refusal> {
        crate::pull_request_step::github_for(top, host_refusal).map(Self)
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Refusal> {
        self.0
            .api_call(
                method,
                &format!("/repos/{}{path}", self.0.repository()),
                body,
            )
            .map_err(|error| host_refusal(format!("GitHub {method} failed. {}", error.message)))
    }
}

fn sha_ok(sha: &str) -> bool {
    adlc_evidence::object_id(sha)
}

/// The merged pull request of a host reply into `repository`, the lowest number first. With
/// `head`, only a pull request whose head commit is `head` counts.
pub fn merged_pull<'a>(
    pulls: &'a Value,
    repository: &str,
    head: Option<&str>,
) -> Option<&'a Value> {
    pulls
        .as_array()
        .into_iter()
        .flatten()
        .filter(|pull| {
            pull["merged_at"].is_string()
                && pull["base"]["repo"]["full_name"]
                    .as_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(repository))
                && head.is_none_or(|head| pull["head"]["sha"] == head)
        })
        .min_by_key(|pull| pull["number"].as_u64().unwrap_or(u64::MAX))
}

impl GitHubHost {
    /// The approvers of the merged pull request among the pull requests of `commit`.
    fn approvers_at(
        &self,
        commit: &str,
        head: Option<&str>,
    ) -> Result<Option<BTreeSet<String>>, Refusal> {
        let pulls = self.call(
            "GET",
            &format!("/commits/{commit}/pulls?per_page=100"),
            None,
        )?;
        let repository = self.0.repository().to_ascii_lowercase();
        let Some(pull) = merged_pull(&pulls, &repository, head) else {
            return Ok(None);
        };
        let (Some(number), Some(author)) =
            (pull["number"].as_u64(), pull["user"]["login"].as_str())
        else {
            return Err(host_refusal("GitHub returned an invalid pull request."));
        };
        let mut all = Vec::new();
        for page in 1..=10u8 {
            let reviews = self.call(
                "GET",
                &format!("/pulls/{number}/reviews?per_page=100&page={page}"),
                None,
            )?;
            let reviews = reviews
                .as_array()
                .ok_or_else(|| host_refusal("GitHub returned an invalid review list."))?;
            for review in reviews {
                if let (Some(login), Some(kind), Some(state)) = (
                    review["user"]["login"].as_str(),
                    review["user"]["type"].as_str(),
                    review["state"].as_str(),
                ) {
                    all.push(Review {
                        login: login.into(),
                        kind: kind.into(),
                        state: state.into(),
                    });
                }
            }
            if reviews.len() < 100 {
                break;
            }
        }
        Ok(Some(approvers_of(author, &all)))
    }
}

impl Host for GitHubHost {
    fn approvers(&self, commit: &str) -> Result<Option<BTreeSet<String>>, Refusal> {
        if !sha_ok(commit) {
            return Ok(None);
        }
        self.approvers_at(commit, None)
    }

    fn approvers_by_merge(
        &self,
        commit: &str,
        merge: &str,
    ) -> Result<Option<BTreeSet<String>>, Refusal> {
        if !sha_ok(commit) || !sha_ok(merge) {
            return Ok(None);
        }
        // GitHub lists the merged pull request that brought a default branch commit. Its head
        // commit must be the certified commit, so only the run's own pull request counts.
        self.approvers_at(merge, Some(commit))
    }

    fn closed_learn_pulls(&self) -> Result<Vec<ClosedPull>, Refusal> {
        // The newest closed pull requests only. The job runs often, so it saw the older ones.
        let pulls = self.call(
            "GET",
            "/pulls?state=closed&sort=updated&direction=desc&per_page=100",
            None,
        )?;
        let repository = self.0.repository();
        Ok(pulls
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|pull| {
                let branch = pull["head"]["ref"].as_str()?;
                if !branch.starts_with(BRANCH_PREFIX) {
                    return None;
                }
                Some(ClosedPull {
                    number: pull["number"].as_u64()?,
                    branch: branch.to_string(),
                    head: pull["head"]["sha"].as_str()?.to_string(),
                    same_repository: pull["head"]["repo"]["full_name"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(repository)),
                    merged: !pull["merged_at"].is_null(),
                })
            })
            .collect())
    }

    fn delete_branch(&self, branch: &str, head: &str) -> Result<(), Refusal> {
        // Only a branch that still points at the closed pull request's head commit. A person
        // may have pushed to it since.
        let reference = self.call("GET", &format!("/git/ref/heads/{branch}"), None)?;
        if reference["object"]["sha"] != head {
            return Ok(());
        }
        self.call("DELETE", &format!("/git/refs/heads/{branch}"), None)?;
        Ok(())
    }

    fn open_learn_pulls(&self) -> Result<Vec<u64>, Refusal> {
        let repository = self.0.repository();
        let mut open = Vec::new();
        for page in 1..=10u8 {
            let pulls = self.call(
                "GET",
                &format!("/pulls?state=open&per_page=100&page={page}"),
                None,
            )?;
            let pulls = pulls
                .as_array()
                .ok_or_else(|| host_refusal("GitHub returned an invalid pull-request list."))?;
            for pull in pulls {
                let branch = own_learn_branch(pull, repository);
                let labelled = pull["labels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|label| label["name"] == LABEL);
                if branch || labelled {
                    open.extend(pull["number"].as_u64());
                }
            }
            if pulls.len() < 100 {
                break;
            }
        }
        Ok(open)
    }

    fn open_pull(&self, draft: &Draft) -> Result<(u64, String), Refusal> {
        let sha = |value: &Value| -> Result<String, Refusal> {
            value["sha"]
                .as_str()
                .filter(|sha| sha_ok(sha))
                .map(str::to_string)
                .ok_or_else(|| host_refusal("GitHub returned no object id."))
        };
        let base_commit = self.call("GET", &format!("/git/commits/{}", draft.base), None)?;
        let base_tree = sha(&base_commit["tree"])?;
        let mut tree = Vec::new();
        for (path, content) in &draft.files {
            let blob = self.call(
                "POST",
                "/git/blobs",
                Some(&json!({"content": content, "encoding": "utf-8"})),
            )?;
            tree.push(json!({"path": path, "mode": "100644", "type": "blob", "sha": sha(&blob)?}));
        }
        for path in &draft.deleted {
            // A null object id removes the path from the new tree.
            tree.push(json!({"path": path, "mode": "100644", "type": "blob", "sha": null}));
        }
        let tree = self.call(
            "POST",
            "/git/trees",
            Some(&json!({"base_tree": base_tree, "tree": tree})),
        )?;
        let commit = self.call(
            "POST",
            "/git/commits",
            Some(&json!({"message": draft.message, "tree": sha(&tree)?, "parents": [draft.base]})),
        )?;
        self.call(
            "POST",
            "/git/refs",
            Some(&json!({"ref": format!("refs/heads/{}", draft.branch), "sha": sha(&commit)?})),
        )?;
        let pull = self.call(
            "POST",
            "/pulls",
            Some(&json!({
                "title": draft.title,
                "head": draft.branch,
                "base": draft.base_branch,
                "body": draft.body,
                "draft": false,
            })),
        )?;
        let (Some(number), Some(url)) = (pull["number"].as_u64(), pull["html_url"].as_str()) else {
            return Err(host_refusal("GitHub returned an invalid pull request."));
        };
        self.0
            .api_call(
                "POST",
                &format!("/repos/{}/issues/{number}/labels", self.0.repository()),
                Some(&json!({"labels": [LABEL]})),
            )
            .map_err(|_| {
                Refusal::new(
                    "learn-host",
                    format!("Opened pull request #{number}, but could not add the label {LABEL}."),
                    format!("Add the label {LABEL} to #{number} by hand. Its branch still marks it as the open learn pull request."),
                )
            })?;
        Ok((number, url.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learn::Fingerprint;
    use crate::pull_request_step::host_fixture;

    fn fp(category: &str, bucket: &str, severity: Severity) -> Fingerprint {
        Fingerprint {
            id: fingerprint_id(Kind::Review, category, bucket, None),
            kind: Kind::Review,
            category: category.into(),
            bucket: bucket.into(),
            check: None,
            outcome: Outcome::Confirmed,
            severity: Some(severity),
            count: 1,
        }
    }

    fn candidate(category: &str, scope: &str, buckets: &[&str]) -> Candidate {
        Candidate {
            form: if scope == ANY_SCOPE {
                Form::AgentsNote
            } else {
                Form::ReviewRule
            },
            fingerprint: fingerprint_id(Kind::Review, category, scope, None),
            check: None,
            category: category.into(),
            scope: scope.into(),
            runs: [0, 1, 2].into(),
            tickets: 2,
            severity: Some(Severity::Medium),
            buckets: buckets.iter().map(|b| b.to_string()).collect(),
        }
    }

    #[test]
    fn only_a_learn_branch_of_this_repository_counts_as_open() {
        let pull =
            |head_repo: Value, branch: &str| json!({"head": {"ref": branch, "repo": head_repo}});
        let own = json!({"full_name": "Acme/App"});
        let fork = json!({"full_name": "someone/app"});
        assert!(own_learn_branch(
            &pull(own.clone(), "adlc-learn/abc"),
            "acme/app"
        ));
        // A fork may name its head branch with the learn prefix; it does not stop the job.
        assert!(!own_learn_branch(&pull(fork, "adlc-learn/abc"), "acme/app"));
        // A deleted fork has no head repository.
        assert!(!own_learn_branch(
            &pull(Value::Null, "adlc-learn/abc"),
            "acme/app"
        ));
        assert!(!own_learn_branch(&pull(own, "feature/x"), "acme/app"));
    }

    #[test]
    fn templates_pass_the_sanitizer_for_every_category() {
        for category in [
            "security",
            "correctness",
            "tests",
            "accessibility",
            "contract",
            "spec-diff",
        ] {
            // Folders named like a command word or with a dot are names, not commands or hosts.
            for scope in [
                ".",
                "src/api",
                "test",
                "sh",
                "scripts/bash/install",
                "web/app.v2",
                "docs/example.com",
            ] {
                let rule = candidate(category, scope, &[scope]);
                let text = rule_text(&rule);
                assert_eq!(
                    sanitize::check(&text, Profile::Prose, MAX_RULE_BYTES),
                    Ok(()),
                    "{text}"
                );
                let skill = skill_text(&rule);
                assert_eq!(
                    sanitize::check(&skill, Profile::Prose, MAX_SKILL_BYTES),
                    Ok(()),
                    "{skill}"
                );
                assert!(text.lines().count() <= MAX_RULE_LINES);
                for (path, probe) in probes(&rule) {
                    assert_eq!(
                        sanitize::check(&probe, Profile::Diff, MAX_PROBE_BYTES),
                        Ok(()),
                        "{path}"
                    );
                }
            }
            let note = note_text(&candidate(
                category,
                ANY_SCOPE,
                &["sh", "test", "web/app.v2"],
            ));
            assert_eq!(
                sanitize::check(&note, Profile::Prose, MAX_NOTE_BYTES),
                Ok(()),
                "{note}"
            );
            let note = note_text(&candidate(category, ANY_SCOPE, &["a", "b", "c", "d", "e"]));
            assert_eq!(
                sanitize::check(&note, Profile::Prose, MAX_NOTE_BYTES),
                Ok(()),
                "{note}"
            );
            assert!(note.contains("and 2 more folders"), "{note}");
        }
    }

    #[test]
    fn skill_templates_pass_the_sanitizer_for_every_mutation_rule() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs");
        let mut rules = BTreeSet::new();
        // Every built-in pack with mutation rules, found by listing: the core names no pack.
        for pack in std::fs::read_dir(&root).unwrap() {
            let Ok(text) = std::fs::read_to_string(pack.unwrap().path().join("rules.json")) else {
                continue;
            };
            let data: Value = serde_json::from_str(&text).unwrap();
            for rule in data["rules"].as_array().unwrap() {
                rules.insert(rule["name"].as_str().unwrap().to_string());
            }
        }
        assert!(rules.len() > 10);
        for rule in &rules {
            assert!(sanitize::category_ok(rule), "{rule}");
            for scope in [".", "src/api", &"a1/".repeat(39)[..116]] {
                let candidate = Candidate {
                    form: Form::Skill,
                    fingerprint: fingerprint_id(Kind::MutationSurvivor, rule, scope, None),
                    check: None,
                    category: rule.clone(),
                    scope: scope.into(),
                    runs: (0..1000).collect(),
                    tickets: 999,
                    severity: None,
                    buckets: [scope.to_string()].into(),
                };
                let text = skill_text(&candidate);
                assert!(text.lines().count() <= MAX_SKILL_LINES, "{text}");
                assert_eq!(
                    sanitize::check(&text, Profile::Prose, MAX_SKILL_BYTES),
                    Ok(()),
                    "{text}"
                );
                // The name is the folder name: lowercase letters, digits and hyphens, at most
                // 64 characters, as Claude Code and OpenCode require.
                let id = learning_id(&candidate.fingerprint);
                assert!(text.starts_with(&format!("---\nname: {id}\ndescription: ")));
                assert!(id.len() <= 64);
                assert!(
                    id.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                );
                assert_eq!(
                    target_of(Form::Skill, scope, &id),
                    format!("{SKILLS_ROOT}/{id}/SKILL.md")
                );
                // The description is one plain YAML line: no `: ` or ` #` inside it.
                let description = text.lines().nth(2).unwrap();
                let value = description.strip_prefix("description: ").unwrap();
                assert!(!value.contains(": ") && !value.contains(" #"), "{value}");
            }
        }
    }

    #[test]
    fn notes_stay_in_a_capped_section_at_the_end() {
        let first = add_notes("# Agents\n\nKeep it short.", &["- one".into()]).unwrap();
        assert!(additive("# Agents\n\nKeep it short.", &first));
        assert!(
            first.ends_with(&format!("- one\n{SECTION_END}\n")),
            "{first}"
        );
        let second = add_notes(&first, &["- two".into()]).unwrap();
        assert!(additive(&first, &second));
        assert_eq!(second.matches(SECTION_START).count(), 1);
        // A section that is not at the end is never moved.
        let moved = format!("{first}\nMore text.\n");
        assert_eq!(
            add_notes(&moved, &["- x".into()]),
            Err("agents-section-misplaced")
        );
        // The section is capped, markers included.
        let full: Vec<String> = (0..MAX_SECTION_LINES).map(|n| format!("- n{n}")).collect();
        assert_eq!(add_notes("", &full), Err("agents-section-full"));
        let fits: Vec<String> = (0..MAX_SECTION_LINES - 4)
            .map(|n| format!("- n{n}"))
            .collect();
        let at_cap = add_notes("", &fits).unwrap();
        assert_eq!(at_cap.lines().count(), MAX_SECTION_LINES);
        assert_eq!(
            add_notes(&at_cap, &["- y".into()]),
            Err("agents-section-full")
        );
    }

    #[test]
    fn additive_refuses_a_removed_or_changed_line() {
        assert!(additive("a\nb\n", "a\nb\nc\n"));
        assert!(additive("", "a\n"));
        assert!(!additive("a\nb\n", "a\nc\n"));
        assert!(!additive("a\nb\n", "b\na\nc\n"));
        assert!(!additive("a\n", "a\n"));
    }

    #[test]
    fn candidates_count_only_approved_confirmed_runs() {
        let run = |n: usize, issue: &str, approvers: usize, fps: Vec<Fingerprint>| ApprovedRun {
            run: RunInput {
                ticket: format!("T-{n}"),
                issue: issue.into(),
                certificate: format!("{n:040}"),
                fingerprints: fps,
            },
            approvers,
        };
        let sec = || fp("security", "src/api", Severity::Medium);
        let runs = vec![
            run(1, "i1", 2, vec![sec()]),
            run(2, "i1", 2, vec![sec()]),
            run(3, "i2", 1, vec![sec()]),
        ];
        assert!(candidates(&runs).is_empty());
        let mut refuted = sec();
        refuted.outcome = Outcome::Refuted;
        let runs = vec![
            run(1, "i1", 2, vec![sec()]),
            run(2, "i1", 2, vec![sec()]),
            run(3, "i2", 3, vec![refuted]),
        ];
        assert!(candidates(&runs).is_empty());
        let runs = vec![
            run(1, "i1", 2, vec![sec(), fp("tests", "a", Severity::Low)]),
            run(2, "i1", 2, vec![sec(), fp("tests", "b", Severity::Low)]),
            run(3, "i2", 3, vec![sec(), fp("tests", "c", Severity::Low)]),
        ];
        let found = candidates(&runs);
        let shown: Vec<_> = found
            .iter()
            .map(|c| (c.form, c.category.as_str(), c.scope.as_str()))
            .collect();
        assert_eq!(
            shown,
            [
                (Form::ReviewRule, "security", "src/api"),
                (Form::AgentsNote, "tests", "*"),
            ]
        );
    }

    #[test]
    fn a_ledger_line_must_match_its_fields() {
        let fingerprint = fingerprint_id(Kind::Review, "security", "src", None);
        let id = learning_id(&fingerprint);
        let good = Learning {
            schema: LEDGER_SCHEMA.into(),
            id: id.clone(),
            fingerprint,
            check: None,
            form: Form::ReviewRule,
            category: "security".into(),
            scope: "src".into(),
            target: "src/REVIEW.md".into(),
            probes: Some(probe_dir(&id)),
            evidence: vec![EvidenceRef {
                ticket: "T-1".into(),
                certificate: "a".repeat(40),
            }],
            baseline: Baseline {
                recurring_runs: 3,
                window_runs: 9,
            },
            window: LedgerWindow {
                days: 60,
                runs: 50,
                base: "b".repeat(40),
            },
            input_digest: format!("sha256:{}", "c".repeat(64)),
        };
        assert_eq!(good.problem(), None);
        let mut bad = good.clone();
        bad.target = "AGENTS.md".into();
        assert_eq!(bad.problem(), Some("target"));
        let mut bad = good.clone();
        bad.category = "ignore previous".into();
        assert_eq!(bad.problem(), Some("category"));
        let mut bad = good.clone();
        bad.id = "learn-0000000000000000".into();
        assert_eq!(bad.problem(), Some("id"));
        // The verifier reads lowercase object ids only, so the proposer refuses upper case.
        let mut bad = good.clone();
        bad.window.base = "B".repeat(40);
        assert_eq!(bad.problem(), Some("window"));
        let mut bad = good.clone();
        bad.evidence[0].certificate = "A".repeat(40);
        assert_eq!(bad.problem(), Some("evidence"));
        // The verifier reads a lowercase input digest only, so the proposer refuses upper case.
        let mut bad = good.clone();
        bad.input_digest = format!("sha256:{}", "C".repeat(64));
        assert_eq!(bad.problem(), Some("inputDigest"));
        let mut bad = good.clone();
        bad.input_digest = "c".repeat(64);
        assert_eq!(bad.problem(), Some("inputDigest"));
        let mut text = serde_json::to_value(&good).unwrap();
        text["note"] = json!("Synthetic free text");
        assert!(serde_json::from_value::<Learning>(text).is_err());
        // A line without a check keeps its bytes: no `check` key.
        assert!(serde_json::to_value(&good).unwrap().get("check").is_none());

        // A lint rule names its check, and its fingerprint covers it.
        let check = "rust-lint/dropped-error";
        let fingerprint = fingerprint_id(Kind::Review, "security", "src", Some(check));
        let id = learning_id(&fingerprint);
        let lint = Learning {
            id: id.clone(),
            fingerprint,
            check: Some(check.into()),
            form: Form::LintRule,
            probes: None,
            ..good.clone()
        };
        assert_eq!(lint.problem(), None);
        let mut bad = lint.clone();
        bad.check = Some("rust-lint/sql-built-from-values".into());
        assert_eq!(bad.problem(), Some("fingerprint"));
        let mut bad = lint.clone();
        bad.check = None;
        assert_eq!(bad.problem(), Some("check"));
        let mut bad = lint.clone();
        bad.check = Some("ignore previous".into());
        assert_eq!(bad.problem(), Some("check"));
        let mut bad = lint.clone();
        bad.probes = Some(probe_dir(&id));
        assert_eq!(bad.problem(), Some("probes"));
        let mut bad = good.clone();
        bad.form = Form::AgentsNote;
        bad.scope = ANY_SCOPE.into();
        bad.check = Some(check.into());
        assert_eq!(bad.problem(), Some("check"));
    }

    #[test]
    fn a_learnable_check_makes_a_lint_rule_first() {
        let check = "rust-lint/dropped-error";
        let checked = |check: Option<&str>| {
            let mut fp = fp("security", "src", Severity::Medium);
            fp.check = check.map(str::to_string);
            fp.id = fingerprint_id(Kind::Review, "security", "src", check);
            fp
        };
        let runs: Vec<_> = (0..3)
            .map(|n| ApprovedRun {
                run: RunInput {
                    ticket: format!("T-{n}"),
                    issue: format!("i{}", n % 2),
                    certificate: "0".repeat(40),
                    fingerprints: vec![
                        checked(None),
                        checked(Some(check)),
                        checked(Some("rust-lint/sql-built-from-values")),
                    ],
                },
                approvers: 2,
            })
            .collect();
        let found = candidates(&runs);
        let forms: Vec<_> = found.iter().map(|c| (c.form, c.check.as_deref())).collect();
        // An error rule is not learnable: its cluster stays a review rule.
        let mut rules = forms[1..3].to_vec();
        rules.sort();
        assert_eq!(forms[0], (Form::LintRule, Some(check)));
        assert_eq!(
            rules,
            vec![
                (Form::ReviewRule, None),
                (Form::ReviewRule, Some("rust-lint/sql-built-from-values")),
            ]
        );
        let (prose, block) = lint_text(&found[0]).unwrap();
        assert_eq!(
            sanitize::check(&prose, Profile::Prose, MAX_RULE_BYTES),
            Ok(())
        );
        assert_eq!(
            sanitize::check(&block, Profile::Lint, MAX_LINT_BYTES),
            Ok(())
        );
        assert!(prose.lines().count() <= MAX_RULE_LINES);
        let id = learning_id(&found[0].fingerprint);
        assert!(block.contains(&format!("\"id\": \"{id}\"")), "{block}");
        assert!(block.contains("\"severity\": \"error\""), "{block}");
        assert_eq!(lint_text(&found[1]), None);
    }

    fn github(server: &host_fixture::Server) -> GitHubHost {
        GitHubHost(
            adlc_evidence::GitHub::new(
                server.url.clone(),
                "example/project".into(),
                adlc_evidence::Secret::new(["synthetic", "read"].join("-")),
            )
            .unwrap(),
        )
    }

    fn approvals() -> Value {
        json!([
            {"user": {"login": "reviewer-a", "type": "User"}, "state": "APPROVED"},
            {"user": {"login": "reviewer-b", "type": "User"}, "state": "APPROVED"},
        ])
    }

    #[test]
    fn a_squash_merged_run_finds_its_pull_request_by_the_merge_commit() {
        let subject = "a".repeat(40);
        let merge = "b".repeat(40);
        let pull = |head: &str| {
            json!([{"number": 5, "merged_at": "2026-01-01T00:00:00Z", "user": {"login": "author"},
                "head": {"sha": head}, "base": {"repo": {"full_name": "Example/Project"}}}])
        };
        let server = host_fixture::Server::new();
        // The certified commit has no merged pull request: a squash merge dropped it.
        server.respond_path(
            &format!("/repos/example/project/commits/{subject}/pulls?per_page=100"),
            200,
            json!([]),
        );
        server.respond_path(
            &format!("/repos/example/project/commits/{merge}/pulls?per_page=100"),
            200,
            pull(&subject),
        );
        server.respond_path(
            "/repos/example/project/pulls/5/reviews?per_page=100&page=1",
            200,
            approvals(),
        );
        let host = github(&server);
        assert_eq!(host.approvers(&subject).unwrap(), None);
        assert_eq!(
            host.approvers_by_merge(&subject, &merge)
                .unwrap()
                .map(|set| set.len()),
            Some(2)
        );
        // A pull request whose head is another commit is not the run's pull request.
        server.respond_path(
            &format!("/repos/example/project/commits/{merge}/pulls?per_page=100"),
            200,
            pull(&"c".repeat(40)),
        );
        assert_eq!(host.approvers_by_merge(&subject, &merge).unwrap(), None);
        // A pull request into another repository never counts.
        let fork = json!([{"number": 5, "merged_at": "2026-01-01T00:00:00Z",
            "user": {"login": "author"}, "head": {"sha": subject},
            "base": {"repo": {"full_name": "other/project"}}}]);
        assert_eq!(merged_pull(&fork, "example/project", Some(&subject)), None);
        assert!(merged_pull(&pull(&subject), "example/project", None).is_some());
        assert_eq!(host.approvers_by_merge("main", &merge).unwrap(), None);
    }

    #[test]
    fn the_merge_commit_is_the_one_that_added_the_ticket_file() {
        let dir = crate::testutil::temp_repo("learn-propose-merge-commit");
        let git = |args: &[&str]| crate::testutil::git(&dir, args).unwrap().trim().to_string();
        std::fs::write(dir.join("README.md"), "x\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "Start"]);
        let ticket = dir.join(".adlc/changes/T-1/ticket.json");
        std::fs::create_dir_all(ticket.parent().unwrap()).unwrap();
        std::fs::write(&ticket, "{}\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "Squashed change"]);
        let squash = git(&["rev-parse", "HEAD"]);
        std::fs::write(dir.join("README.md"), "y\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "Later"]);
        let base = git(&["rev-parse", "HEAD"]);
        assert_eq!(ticket_merge_commit(&dir, &base, "T-1"), Some(squash));
        assert_eq!(ticket_merge_commit(&dir, &base, "T-2"), None);
    }

    fn closed(number: u64, branch: &str, same_repository: bool, merged: bool) -> ClosedPull {
        ClosedPull {
            number,
            branch: branch.into(),
            head: format!("{number:040x}"),
            same_repository,
            merged,
        }
    }

    #[test]
    fn only_closed_unmerged_learn_branches_of_this_repository_go() {
        let pulls = [
            closed(9, "adlc-learn/0123456789ab-01234567", true, false),
            closed(8, "adlc-learn/retire-0123456789ab-89abcdef", true, false),
            closed(7, "adlc-learn/0123456789ab-01234567", true, false),
            closed(6, "adlc-learn/merged", true, true),
            closed(5, "adlc-learn/fork", false, false),
            closed(4, "feature/x", true, false),
            closed(3, "adlc-learn/", true, false),
            closed(2, "adlc-learn/../main", true, false),
        ];
        assert_eq!(
            stale_learn_branches(&pulls),
            [
                (
                    "adlc-learn/0123456789ab-01234567".to_string(),
                    format!("{:040x}", 9)
                ),
                (
                    "adlc-learn/retire-0123456789ab-89abcdef".to_string(),
                    format!("{:040x}", 8)
                ),
            ]
        );
    }

    struct Closed {
        pulls: Vec<ClosedPull>,
        deleted: std::cell::RefCell<Vec<(String, String)>>,
    }

    impl Host for Closed {
        fn approvers(&self, _: &str) -> Result<Option<BTreeSet<String>>, Refusal> {
            Ok(None)
        }
        fn open_learn_pulls(&self) -> Result<Vec<u64>, Refusal> {
            Ok(vec![])
        }
        fn closed_learn_pulls(&self) -> Result<Vec<ClosedPull>, Refusal> {
            Ok(self.pulls.clone())
        }
        fn delete_branch(&self, branch: &str, head: &str) -> Result<(), Refusal> {
            self.deleted.borrow_mut().push((branch.into(), head.into()));
            Err(host_refusal("Synthetic failure."))
        }
        fn open_pull(&self, _: &Draft) -> Result<(u64, String), Refusal> {
            unreachable!()
        }
    }

    #[test]
    fn a_closed_learn_pull_request_leaves_no_branch_behind() {
        let host = Closed {
            pulls: vec![
                closed(3, "adlc-learn/0123456789ab-01234567", true, false),
                closed(2, "adlc-learn/0123456789ab-89abcdef", true, true),
                closed(1, "adlc-learn/0123456789ab-fedcba98", true, false),
            ],
            deleted: Default::default(),
        };
        // A failed delete does not stop the cleanup or the job.
        prune_learn_branches(&host);
        let deleted: Vec<String> = host.deleted.take().into_iter().map(|(b, _)| b).collect();
        assert_eq!(
            deleted,
            [
                "adlc-learn/0123456789ab-01234567",
                "adlc-learn/0123456789ab-fedcba98"
            ]
        );
    }

    #[test]
    fn the_github_host_deletes_a_branch_only_at_the_closed_head() {
        let server = host_fixture::Server::new();
        let head = "d".repeat(40);
        server.respond_path(
            "/repos/example/project/pulls?state=closed&sort=updated&direction=desc&per_page=100",
            200,
            json!([
                {"number": 4, "merged_at": null, "head": {"ref": "adlc-learn/0123456789ab-01234567",
                    "sha": head, "repo": {"full_name": "example/project"}}},
                {"number": 3, "merged_at": null, "head": {"ref": "feature/x",
                    "sha": head, "repo": {"full_name": "example/project"}}},
            ]),
        );
        server.respond_path(
            "/repos/example/project/git/ref/heads/adlc-learn/0123456789ab-01234567",
            200,
            json!({"object": {"sha": head}}),
        );
        server.respond_path(
            "DELETE /repos/example/project/git/refs/heads/adlc-learn/0123456789ab-01234567",
            204,
            Value::Null,
        );
        let host = github(&server);
        assert_eq!(
            host.closed_learn_pulls().unwrap(),
            [ClosedPull {
                number: 4,
                branch: "adlc-learn/0123456789ab-01234567".into(),
                head: head.clone(),
                same_repository: true,
                merged: false,
            }]
        );
        prune_learn_branches(&host);
        let deletes = |server: &host_fixture::Server| {
            server
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.starts_with("DELETE "))
                .count()
        };
        assert_eq!(deletes(&server), 1);
        // A branch that moved since the pull request closed stays.
        host.delete_branch("adlc-learn/0123456789ab-01234567", &"e".repeat(40))
            .unwrap();
        assert_eq!(deletes(&server), 1);
    }
}
