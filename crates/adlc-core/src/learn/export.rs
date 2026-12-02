//! `learn export`: the merged learnings of the default branch in a portable form (contract
//! §7.1, "Export learnings").
//!
//! The export is read-only. It reads the ledger and the target files of the default branch
//! commit, never the working tree, and it asks no host and calls no model. It holds the
//! schema-checked fields of each learning that its target file still holds, and counts. It
//! never holds finding text, prose copied from a file, evidence references, ticket ids or
//! certificate commits.

use super::propose::{self, ANY_SCOPE, Baseline, Form, Learning, learning_id};
use super::retire::{self, Ledger, Located};
use super::{fingerprint_id, sanitize};
use crate::refusal::Refusal;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The schema of an export document.
pub const EXPORT_SCHEMA: &str = "adlc.learn-export/1";

/// Whether the target text of a learning still matches the template that wrote it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Text {
    /// The section or line matches its template.
    Template,
    /// A person edited the section or line. The learning still holds, but its text is theirs.
    Edited,
}

/// The tool that wrote the export.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub version: String,
}

/// One learning of the export.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exported {
    pub id: String,
    pub fingerprint: String,
    pub form: Form,
    pub category: String,
    pub scope: String,
    /// The fingerprint check, or `null` without one. The key is always present.
    pub check: Option<String>,
    pub target: String,
    pub text: Text,
    pub baseline: Baseline,
}

/// The learnings of the export, counted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Counts {
    pub by_form: BTreeMap<String, usize>,
    pub by_category: BTreeMap<String, usize>,
    /// The pack of each check, the part before `/`. A learning without a check counts in none.
    pub by_pack: BTreeMap<String, usize>,
}

/// The export document, schema `adlc.learn-export/1`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Export {
    pub schema: String,
    /// The default branch commit that the ledger and the targets were read from.
    pub base: String,
    pub tool: Tool,
    /// The active learnings that their target still holds, by id.
    pub learnings: Vec<Exported>,
    pub counts: Counts,
    /// The learnings of the ledger that a `retired` line retires.
    pub retired: usize,
    /// The active learnings that their target no longer holds.
    pub not_held: usize,
}

fn form_code(form: Form) -> &'static str {
    match form {
        Form::ReviewRule => "review-rule",
        Form::LintRule => "lint-rule",
        Form::AgentsNote => "agents-note",
        Form::Skill => "skill",
    }
}

/// The counts of a list of learnings.
pub fn counts(learnings: &[Exported]) -> Counts {
    let mut counts = Counts::default();
    for learning in learnings {
        *counts
            .by_form
            .entry(form_code(learning.form).into())
            .or_default() += 1;
        *counts
            .by_category
            .entry(learning.category.clone())
            .or_default() += 1;
        if let Some((pack, _)) = learning.check.as_deref().and_then(|c| c.split_once('/')) {
            *counts.by_pack.entry(pack.into()).or_default() += 1;
        }
    }
    counts
}

/// Builds the export of a checked ledger. `located` says where each active learning stands in
/// its target file. A learning id that appears twice is exported once.
pub fn build(
    base: &str,
    version: &str,
    ledger: &Ledger,
    located: &mut dyn FnMut(&Learning) -> Located,
) -> Export {
    let mut seen = BTreeSet::new();
    let mut learnings = Vec::new();
    let mut not_held = 0;
    for learning in ledger.active() {
        if !seen.insert(learning.id.clone()) {
            continue;
        }
        let text = match located(&learning) {
            Located::Gone => {
                not_held += 1;
                continue;
            }
            Located::Edited => Text::Edited,
            Located::Intact { .. } => Text::Template,
        };
        learnings.push(Exported {
            id: learning.id,
            fingerprint: learning.fingerprint,
            form: learning.form,
            category: learning.category,
            scope: learning.scope,
            check: learning.check,
            target: learning.target,
            text,
            baseline: learning.baseline,
        });
    }
    learnings.sort_by(|a, b| a.id.cmp(&b.id));
    Export {
        schema: EXPORT_SCHEMA.into(),
        base: base.into(),
        tool: Tool {
            version: version.into(),
        },
        counts: counts(&learnings),
        learnings,
        retired: ledger.retired.len(),
        not_held,
    }
}

fn hex(text: &str, lengths: &[usize]) -> bool {
    lengths.contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn version_ok(version: &str) -> bool {
    (1..=64).contains(&version.len())
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
}

/// Why one learning of an export breaks the schema, or `None`.
fn learning_problem(learning: &Exported) -> Option<&'static str> {
    if !sanitize::category_ok(&learning.category) {
        return Some("category");
    }
    let scope_ok = match learning.form {
        Form::ReviewRule | Form::LintRule | Form::Skill => sanitize::bucket_ok(&learning.scope),
        Form::AgentsNote => learning.scope == ANY_SCOPE,
    };
    if !scope_ok {
        return Some("scope");
    }
    let check_ok = match (learning.form, learning.check.as_deref()) {
        (Form::AgentsNote | Form::Skill, check) => check.is_none(),
        (Form::LintRule, check) => check.is_some_and(sanitize::check_ok),
        (Form::ReviewRule, check) => check.is_none_or(sanitize::check_ok),
    };
    if !check_ok {
        return Some("check");
    }
    let fingerprint = fingerprint_id(
        learning.form.kind(),
        &learning.category,
        &learning.scope,
        learning.check.as_deref(),
    );
    if learning.fingerprint != fingerprint {
        return Some("fingerprint");
    }
    if learning.id != learning_id(&learning.fingerprint) {
        return Some("id");
    }
    if learning.target != propose::target_of(learning.form, &learning.scope, &learning.id) {
        return Some("target");
    }
    if learning.baseline.recurring_runs == 0
        || learning.baseline.recurring_runs > learning.baseline.window_runs
    {
        return Some("baseline");
    }
    None
}

/// Checks an export document against the schema `adlc.learn-export/1`. It returns the
/// document, or the code of the first rule it breaks:
///
/// - `shape`: a missing, unknown or mistyped field, or a learning without a `check` key;
/// - `schema`, `base` or `tool`: a top-level field with a wrong value;
/// - `category`, `scope`, `check`, `fingerprint`, `id`, `target` or `baseline`: a learning
///   field that breaks the rules of the ledger;
/// - `order`: learnings not in strict id order;
/// - `counts`: counts that do not match the learnings.
pub fn check(value: &Value) -> Result<Export, &'static str> {
    let check_keys = value["learnings"]
        .as_array()
        .is_none_or(|all| all.iter().all(|l| l.get("check").is_some()));
    if !check_keys {
        return Err("shape");
    }
    let export: Export = serde_json::from_value(value.clone()).map_err(|_| "shape")?;
    if export.schema != EXPORT_SCHEMA {
        return Err("schema");
    }
    if !hex(&export.base, &[40, 64]) {
        return Err("base");
    }
    if !version_ok(&export.tool.version) {
        return Err("tool");
    }
    for learning in &export.learnings {
        if let Some(why) = learning_problem(learning) {
            return Err(why);
        }
    }
    if export
        .learnings
        .windows(2)
        .any(|pair| pair[0].id >= pair[1].id)
    {
        return Err("order");
    }
    if export.counts != counts(&export.learnings) {
        return Err("counts");
    }
    Ok(export)
}

fn no_base() -> Refusal {
    Refusal::new(
        "learn-no-base",
        "Cannot find the default branch to read the ledger.",
        "Fetch origin so that refs/remotes/origin/HEAD, main or master names a commit, then run adlc-next learn export again.",
    )
}

/// Exports the merged learnings of the default branch. It writes nothing.
pub fn export(cwd: &Path) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let top = &repo.top;
    let base = retire::default_base(top).map_err(|_| no_base())?;
    let ledger_text = propose::base_ledger_text(top, &base)?;
    let ledger = retire::parse_ledger(ledger_text.as_deref().unwrap_or_default())?;
    // Each target is read once. A target that is not a regular file holds no learning.
    let mut files: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut located = |learning: &Learning| {
        let text = files.entry(learning.target.clone()).or_insert_with(|| {
            propose::base_file(top, &base, &learning.target)
                .ok()
                .flatten()
        });
        retire::locate(learning, text.as_deref())
    };
    let document = build(&base, crate::version(), &ledger, &mut located);
    let value = serde_json::to_value(&document).expect("export JSON");
    if let Err(why) = check(&value) {
        return Err(Refusal::new(
            "learn-export",
            format!("The export breaks its schema ({why})."),
            "Report this as a bug in adlc-next; nothing was written.",
        ));
    }
    Ok(json!({"ok": true, "export": value}))
}
