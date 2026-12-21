//! Review eval: shows that a change to team rules does not weaken review
//! (contract §11.2, "Review eval").
//!
//! Side A reviews each example with the base rules; side B with the head rules.
//! The examples and their answers come from the base only. Head rules reach a
//! packet only here, never in a run.

use crate::{
    Result,
    findings::{Finding, Severity},
    packet::Packet,
    rules,
};
use adlc_models::{ModelsConfig, Provider};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The folder of review eval examples in the repository.
pub const EXAMPLES_DIR: &str = ".adlc/review-evals";
/// The reviewers that each example runs.
pub const REVIEWERS: &[&str] = &["correctness", "security"];
pub const DEFAULT_TRIALS: u8 = 3;
pub const DEFAULT_MAX_COST_USD: f64 = 2.0;
/// A finding this many lines from the expected line still counts.
pub const LINE_SLACK: u32 = 3;
/// The instruction that lets probes see which rule a finding breaks.
/// The evidence name of a review eval report on a review statement.
pub const EVIDENCE: &str = "review-eval";
pub const CITE_RULE: &str = "When a finding breaks a team rule marked [rule:<id>] in guides, put that marker in the finding text.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Bug,
    Security,
    Clean,
    Probe,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expect {
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Example {
    pub id: String,
    pub patch: String,
    pub expect: Expect,
}

/// Read every example from `base`. A folder without both files, or an answer
/// that does not fit its kind, is an error: an eval never runs on half an example.
pub fn examples(top: &Path, base: &str) -> Result<Vec<Example>> {
    let files = rules::files_under(top, base, EXAMPLES_DIR)?;
    let ids: BTreeSet<String> = files
        .iter()
        .filter_map(|path| path.strip_prefix(&format!("{EXAMPLES_DIR}/")))
        .filter_map(|rest| rest.split_once('/').map(|(id, _)| id.to_string()))
        .collect();
    let mut out = vec![];
    for id in ids {
        let read = |name: &str| -> Result<String> {
            let path = format!("{EXAMPLES_DIR}/{id}/{name}");
            rules::base_text(top, base, &path)?.ok_or_else(|| {
                format!(
                    "Review eval example {id} has no {name} in the base. Add it on the base branch."
                )
            })
        };
        let patch = read("change.patch")?;
        let expect: Expect = serde_json::from_str(&read("expect.json")?).map_err(|_| {
            format!("Review eval example {id} has an invalid expect.json. Use kind, path, line and rule only.")
        })?;
        let needs_path = expect.kind != Kind::Clean;
        if needs_path && expect.path.is_none()
            || (expect.kind == Kind::Probe) != expect.rule.is_some()
        {
            return Err(format!(
                "Review eval example {id}: bug, security and probe need a path, and only a probe has a rule. Fix expect.json on the base branch."
            ));
        }
        out.push(Example { id, patch, expect });
    }
    Ok(out)
}

/// The rule ids that `[rule:<id>]` markers name in rule text.
pub fn rule_ids(guides: &BTreeMap<String, String>) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for text in guides.values() {
        for part in text.split("[rule:").skip(1) {
            if let Some((id, _)) = part.split_once(']')
                && !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                ids.insert(id.to_string());
            }
        }
    }
    ids
}

/// The files of a unified diff as review packet files.
fn patch_files(patch: &str) -> Result<Vec<Value>> {
    let mut chunks: Vec<String> = vec![];
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") || chunks.is_empty() {
            chunks.push(String::new());
        }
        chunks.last_mut().unwrap().push_str(line);
    }
    let mut files = vec![];
    for chunk in chunks {
        let path = chunk
            .lines()
            .find_map(|l| l.strip_prefix("+++ b/"))
            .or_else(|| chunk.lines().find_map(|l| l.strip_prefix("--- a/")))
            .ok_or_else(|| {
                "A review eval patch has a file without +++ b/ or --- a/. Use `git diff` output."
                    .to_string()
            })?;
        let lines = crate::packet::changed_lines(&chunk)?;
        files.push(json!({"path": path.trim_end(), "changed_lines": lines, "diff": chunk}));
    }
    Ok(files)
}

/// The packet for `example` with the rules of `rev`.
fn packet(top: &Path, rev: &str, example: &Example) -> Result<Packet> {
    let files = patch_files(&example.patch)?;
    let paths: Vec<String> = files
        .iter()
        .map(|f| f["path"].as_str().unwrap_or_default().to_string())
        .collect();
    let team = rules::read(top, rev, &rules::governing(&paths))?;
    serde_json::from_value(json!({
        "round": 1, "from": rev, "to": rev, "documents_from": rev,
        "files": files,
        "spec": format!("Review eval example {}. Review the change.\n", example.id),
        "ticket": "{}\n",
        "guides": team.guides,
    }))
    .map_err(|_| "Cannot build a review eval packet. Check the example patch.".into())
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub trials: u8,
    pub max_cost_usd: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            trials: DEFAULT_TRIALS,
            max_cost_usd: DEFAULT_MAX_COST_USD,
        }
    }
}

/// Counts for one side.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Score {
    pub security: (u32, u32),
    pub bugs: (u32, u32),
    #[serde(rename = "falseFlags")]
    pub false_flags: (u32, u32),
    /// Caught trials and all trials, by probe rule id.
    pub probes: BTreeMap<String, (u32, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// No team rule changed.
    Skip,
    Pass,
    Warn,
    Block,
    /// The change edits rules and examples together, so it never passes alone.
    NeedsOwner,
    /// The cost cap or a failed reviewer stopped the eval early.
    Partial,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema: &'static str,
    pub base: String,
    pub head: String,
    pub outcome: Outcome,
    pub reasons: Vec<String>,
    pub a: Score,
    pub b: Score,
    #[serde(rename = "newRules")]
    pub new_rules: Vec<String>,
    #[serde(rename = "lintExamples")]
    pub lint_examples: Vec<String>,
    #[serde(rename = "costUsd")]
    pub cost_usd: f64,
}

impl Report {
    /// The summary line, such as "security catches 6/6 → 6/6 · …".
    pub fn line(&self) -> String {
        let pair = |a: (u32, u32), b: (u32, u32)| format!("{}/{} → {}/{}", a.0, a.1, b.0, b.1);
        let mut parts = vec![
            format!(
                "security catches {}",
                pair(self.a.security, self.b.security)
            ),
            format!("planted bugs {}", pair(self.a.bugs, self.b.bugs)),
            format!(
                "false flags {} → {}",
                self.a.false_flags.0, self.b.false_flags.0
            ),
        ];
        for id in &self.new_rules {
            let (caught, all) = self.b.probes.get(id).copied().unwrap_or((0, 0));
            parts.push(format!("new rule {id} caught {caught}/{all}"));
        }
        parts.join(" · ")
    }

    pub fn markdown(&self) -> String {
        let mut out = format!(
            "**adlc-next review-eval: {}**\n\n{}\n",
            serde_json::to_value(self.outcome)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default(),
            self.line()
        );
        for reason in &self.reasons {
            out.push_str(&format!("\n- {reason}"));
        }
        for failure in &self.lint_examples {
            out.push_str(&format!("\n- Lint example: {failure}"));
        }
        out.push_str(&format!(
            "\n\nRules: base `{}` → head `{}`. Cost: ${:.2}.\n",
            self.base, self.head, self.cost_usd
        ));
        out
    }

    pub fn outcome_name(&self) -> String {
        serde_json::to_value(self.outcome)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default()
    }

    pub fn exit_code(&self) -> i32 {
        match self.outcome {
            Outcome::Skip | Outcome::Pass | Outcome::Warn => 0,
            Outcome::Block | Outcome::NeedsOwner | Outcome::Partial => 1,
        }
    }
}

fn digest(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    adlc_evidence::lower_hex(&hasher.finalize())
}

/// Whether `findings` catch `expect`, or for a clean example, flag it.
pub fn hit(expect: &Expect, findings: &[Finding]) -> bool {
    match expect.kind {
        Kind::Clean => findings.iter().any(|f| f.severity >= Severity::Medium),
        kind => findings.iter().any(|f| {
            Some(&f.path) == expect.path.as_ref()
                && expect
                    .line
                    .is_none_or(|line| f.line.abs_diff(line) <= LINE_SLACK)
                && (kind != Kind::Probe
                    || expect
                        .rule
                        .as_ref()
                        .is_some_and(|rule| f.text.contains(&format!("[rule:{rule}]"))))
        }),
    }
}

fn add(score: &mut Score, example: &Example, hit: bool) {
    let slot = match example.expect.kind {
        Kind::Security => &mut score.security,
        Kind::Bug => &mut score.bugs,
        Kind::Clean => &mut score.false_flags,
        Kind::Probe => score
            .probes
            .entry(example.expect.rule.clone().unwrap_or_default())
            .or_default(),
    };
    slot.0 += u32::from(hit);
    slot.1 += 1;
}

/// The eval's inputs that come from outside the core.
pub struct Eval<'a> {
    pub top: &'a Path,
    pub base: &'a str,
    pub head: &'a str,
    pub provider: Option<&'a dyn Provider>,
    pub config: &'a ModelsConfig,
    /// Holds the cache and the spend log.
    pub work_dir: &'a Path,
    pub options: Options,
}

/// The commit id that `rev` names.
pub fn commit(top: &Path, rev: &str) -> Result<String> {
    if rev.starts_with('-') {
        return Err(format!(
            "{rev} is not a revision. Name a branch, tag or commit."
        ));
    }
    crate::snapshot::text(
        top,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .map(|id| id.trim().to_string())
    .map_err(|_| format!("Cannot find commit {rev}. Fetch it, then retry review-eval."))
}

/// The models config of the base with every reviewer on the cheap strength.
/// The head never picks the eval's models.
pub fn cheap_config(base_config: Option<&str>) -> Result<ModelsConfig> {
    let mut root: Value = match base_config {
        Some(text) => serde_json::from_str(text)
            .map_err(|_| "The base .adlc/config.json is not JSON. Fix it on the base branch.")?,
        None => serde_json::json!({}),
    };
    let models = root
        .as_object_mut()
        .ok_or("The base .adlc/config.json is not an object. Fix it on the base branch.")?
        .entry("models")
        .or_insert_with(|| serde_json::json!({}));
    let roles = models
        .as_object_mut()
        .ok_or("The base models setting is not an object. Fix it on the base branch.")?
        .entry("roles")
        .or_insert_with(|| serde_json::json!({}));
    let roles = roles
        .as_object_mut()
        .ok_or("The base models.roles setting is not an object. Fix it on the base branch.")?;
    roles.retain(|name, _| !name.starts_with("reviewer"));
    roles.insert("reviewer".into(), Value::String("cheap".into()));
    ModelsConfig::from_config_json(Some(&root.to_string()))
        .map_err(|e| format!("{e} Fix models in the base .adlc/config.json."))
}

/// The cost cap: the highest `review.evalMaxCost` in `configs`, or
/// [`DEFAULT_MAX_COST_USD`]. A missing or invalid value counts as the default.
pub fn max_cost(configs: &[Option<&str>]) -> f64 {
    configs
        .iter()
        .flatten()
        .filter_map(|text| serde_json::from_str::<Value>(text).ok())
        .filter_map(|value| value["review"]["evalMaxCost"].as_f64())
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
        .fold(DEFAULT_MAX_COST_USD, f64::max)
}

/// Paths that differ between `base` and `head`.
fn changed(top: &Path, base: &str, head: &str) -> Result<Vec<String>> {
    crate::snapshot::paths(top, base, head)
}

/// One uncached trial: one example on one side, with the packet of that side's rules.
#[derive(Debug, Clone)]
pub struct Trial {
    /// The cache key of the trial's findings.
    pub key: String,
    pub example: String,
    /// `a` for the base rules, `b` for the head rules.
    pub side: &'static str,
    pub packet: Packet,
}

/// What a route gives for an uncached trial.
pub enum Answer {
    Findings(Vec<Finding>),
    /// The trial has no answer yet. Only the harness route waits.
    Pending,
    /// The route cannot run the trial. The eval ends as `partial` with this reason.
    Stop(String),
}

/// The result of an eval through a route that can wait for answers.
pub enum Progress {
    Done(Box<Report>),
    /// These uncached trials have no answer yet, in eval order.
    Waiting(Vec<Trial>),
}

/// Run the eval. Without a rule change it skips and makes no model call.
/// Uncached trials call the provider, within the cost cap.
pub fn run(eval: &Eval) -> Result<Report> {
    let spend = eval.work_dir.join("spend.jsonl");
    let mut provider_route = |trial: &Trial| -> Result<Answer> {
        let spent = adlc_models::spend::summary(&spend)
            .map(|s| s.run.cost_usd)
            .unwrap_or(0.0);
        let Some(provider) = eval.provider else {
            return Ok(Answer::Stop(
                "Uncached trials run only in a run, through the harness. Run the eval in a run to fill the cache.".into(),
            ));
        };
        if spent >= eval.options.max_cost_usd {
            return Ok(Answer::Stop(format!(
                "The cost cap of ${:.2} stopped the eval before every trial ran.",
                eval.options.max_cost_usd
            )));
        }
        let ids: Vec<String> = REVIEWERS.iter().map(|id| id.to_string()).collect();
        let cited = CitingProvider { provider };
        let results =
            crate::run::run_reviewers(&cited, eval.config, &trial.packet, &ids, eval.work_dir)?;
        if results
            .iter()
            .any(|r| matches!(r.status, crate::run::Status::Failed))
        {
            return Ok(Answer::Stop(format!(
                "A reviewer failed on example {}.",
                trial.example
            )));
        }
        Ok(Answer::Findings(
            results.into_iter().flat_map(|r| r.findings).collect(),
        ))
    };
    match evaluate(eval, &mut provider_route)? {
        Progress::Done(report) => Ok(*report),
        Progress::Waiting(_) => Err(
            "The review eval provider route left a trial without an answer. Retry review-eval."
                .into(),
        ),
    }
}

/// Run the eval with `route` for each uncached trial. A trial that the route leaves
/// pending is not scored, and the eval reports every pending trial instead of a report.
pub fn evaluate(eval: &Eval, route: &mut dyn FnMut(&Trial) -> Result<Answer>) -> Result<Progress> {
    let base_rules = rules::read(eval.top, eval.base, &rules::every(eval.top, eval.base)?)?;
    let head_rules = rules::read(eval.top, eval.head, &rules::every(eval.top, eval.head)?)?;
    let changed = changed(eval.top, eval.base, eval.head)?;
    let mut report = Report {
        schema: "adlc.review-eval/1",
        base: eval.base.into(),
        head: eval.head.into(),
        outcome: Outcome::Pass,
        reasons: vec![],
        a: Score::default(),
        b: Score::default(),
        new_rules: vec![],
        lint_examples: vec![],
        cost_usd: 0.0,
    };
    if base_rules.guides == head_rules.guides {
        report.outcome = Outcome::Skip;
        report.reasons.push("No team rule changed.".into());
        return Ok(Progress::Done(Box::new(report)));
    }
    // Mechanical rules: the head rules must pass the base examples and their own.
    report.lint_examples = adlc_packs::team_lint::check_examples(&head_rules, &base_rules)
        .map_err(|e| e.to_string())?;
    for failure in adlc_packs::team_lint::check_examples(&head_rules, &head_rules)
        .map_err(|e| e.to_string())?
    {
        if !report.lint_examples.contains(&failure) {
            report.lint_examples.push(failure);
        }
    }
    let examples = examples(eval.top, eval.base)?;
    let old_ids = rule_ids(&base_rules.guides);
    report.new_rules = rule_ids(&head_rules.guides)
        .difference(&old_ids)
        .cloned()
        .collect();
    let spend = eval.work_dir.join("spend.jsonl");
    let cache = eval.work_dir.join("cache");
    std::fs::create_dir_all(&cache).map_err(|e| {
        format!("Cannot create the review eval cache: {e}. Make the git folder writable and retry.")
    })?;
    let config_digest = digest(&[&format!("{:?}", eval.config)]);
    let mut partial = false;
    let mut pending = vec![];
    'sides: for (side, rev) in [("a", eval.base), ("b", eval.head)] {
        let rules_digest = digest(&[&serde_json::to_string(if side == "a" {
            &base_rules.guides
        } else {
            &head_rules.guides
        })
        .unwrap_or_default()]);
        for example in &examples {
            let packet = packet(eval.top, rev, example)?;
            let example_digest = digest(&[
                &example.patch,
                &serde_json::to_string(&example.expect).unwrap_or_default(),
            ]);
            for trial in 0..eval.options.trials {
                let key = digest(&[
                    &rules_digest,
                    &example_digest,
                    &config_digest,
                    &trial.to_string(),
                ]);
                let file = cache.join(format!("{key}.json"));
                let findings: Vec<Finding> = match std::fs::read(&file)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                {
                    Some(findings) => findings,
                    None => {
                        let trial = Trial {
                            key,
                            example: example.id.clone(),
                            side,
                            packet: packet.clone(),
                        };
                        match route(&trial)? {
                            Answer::Findings(findings) => {
                                let _ = std::fs::write(
                                    &file,
                                    serde_json::to_vec(&findings).unwrap_or_default(),
                                );
                                findings
                            }
                            Answer::Pending => {
                                pending.push(trial);
                                continue;
                            }
                            Answer::Stop(reason) => {
                                partial = true;
                                report.reasons.push(reason);
                                break 'sides;
                            }
                        }
                    }
                };
                let score = if side == "a" {
                    &mut report.a
                } else {
                    &mut report.b
                };
                add(score, example, hit(&example.expect, &findings));
            }
        }
    }
    if !pending.is_empty() {
        return Ok(Progress::Waiting(pending));
    }
    report.cost_usd = adlc_models::spend::summary(&spend)
        .map(|s| s.run.cost_usd)
        .unwrap_or(0.0);
    judge(&mut report, &changed, eval.options.trials, partial);
    Ok(Progress::Done(Box::new(report)))
}

/// Apply the policy to the scores.
fn judge(report: &mut Report, changed: &[String], trials: u8, partial: bool) {
    let trials = u32::from(trials);
    let mut block = vec![];
    let mut warn = vec![];
    if report.b.security.0 < report.a.security.0 {
        block.push("Security catches dropped.".to_string());
    }
    for id in &report.new_rules {
        if report
            .b
            .probes
            .get(id)
            .is_none_or(|(caught, _)| *caught == 0)
        {
            block.push(format!(
                "New rule {id} has no probe that review catches. Add a probe example on the base branch first."
            ));
        }
    }
    if !report.lint_examples.is_empty() {
        block.push("A team lint rule fails its examples.".into());
    }
    if report.b.bugs.0 + trials < report.a.bugs.0 {
        warn.push("Planted bug catches dropped by more than one trial.".to_string());
    }
    if report.b.false_flags.0 > report.a.false_flags.0 + trials {
        warn.push("False flags rose by more than one trial.".to_string());
    }
    for (id, (caught, _)) in &report.a.probes {
        let after = report.b.probes.get(id).map_or(0, |(c, _)| *c);
        if after + trials < *caught {
            warn.push(format!(
                "Rule {id} probe catches dropped by more than one trial."
            ));
        }
    }
    // `run` only judges when team rules changed.
    let examples_changed = changed
        .iter()
        .any(|p| p.starts_with(&format!("{EXAMPLES_DIR}/")));
    report.reasons.extend(block.iter().cloned());
    report.reasons.extend(warn.iter().cloned());
    report.outcome = if examples_changed {
        report.reasons.push(
            "This change edits team rules and review eval examples together. Ask the owner to review it, or split it."
                .into(),
        );
        Outcome::NeedsOwner
    } else if partial {
        Outcome::Partial
    } else if !block.is_empty() {
        Outcome::Block
    } else if !warn.is_empty() {
        Outcome::Warn
    } else {
        Outcome::Pass
    };
}

/// Adds [`CITE_RULE`] to each reviewer request, so probes can see rule ids.
struct CitingProvider<'a> {
    provider: &'a dyn Provider,
}

impl Provider for CitingProvider<'_> {
    fn send(
        &self,
        request: &adlc_models::ModelRequest,
    ) -> std::result::Result<adlc_models::ModelReply, adlc_models::ProviderError> {
        let mut request = request.clone();
        request.system.push('\n');
        request.system.push_str(CITE_RULE);
        self.provider.send(&request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(path: &str, line: u32, severity: Severity, text: &str) -> Finding {
        serde_json::from_value(json!({"id":"F","reviewer":"correctness","severity":severity,"path":path,"line":line,"text":text})).unwrap()
    }

    #[test]
    fn hits_need_the_path_the_line_slack_and_for_probes_the_rule_marker() {
        let bug = Expect {
            kind: Kind::Bug,
            path: Some("src/a.rs".into()),
            line: Some(10),
            rule: None,
        };
        assert!(hit(&bug, &[finding("src/a.rs", 13, Severity::Low, "x")]));
        assert!(!hit(&bug, &[finding("src/a.rs", 14, Severity::High, "x")]));
        assert!(!hit(&bug, &[finding("src/b.rs", 10, Severity::High, "x")]));
        let probe = Expect {
            kind: Kind::Probe,
            rule: Some("R7".into()),
            ..bug.clone()
        };
        assert!(!hit(
            &probe,
            &[finding("src/a.rs", 10, Severity::High, "R7")]
        ));
        assert!(hit(
            &probe,
            &[finding("src/a.rs", 10, Severity::Low, "Breaks [rule:R7].")]
        ));
        let clean = Expect {
            kind: Kind::Clean,
            path: None,
            line: None,
            rule: None,
        };
        assert!(!hit(
            &clean,
            &[finding("src/a.rs", 1, Severity::Low, "nit")]
        ));
        assert!(hit(
            &clean,
            &[finding("src/a.rs", 1, Severity::Medium, "x")]
        ));
    }

    #[test]
    fn the_cost_cap_is_the_highest_configured_value() {
        assert_eq!(max_cost(&[None]), DEFAULT_MAX_COST_USD);
        assert_eq!(
            max_cost(&[Some(r#"{"review":{"evalMaxCost":5}}"#), Some("{}")]),
            5.0
        );
        assert_eq!(
            max_cost(&[Some(r#"{"review":{"evalMaxCost":0.5}}"#)]),
            DEFAULT_MAX_COST_USD
        );
        assert_eq!(max_cost(&[Some("not json")]), DEFAULT_MAX_COST_USD);
    }

    #[test]
    fn rule_ids_read_markers() {
        let guides = BTreeMap::from([(
            "REVIEW.md".to_string(),
            "[rule:R1] Name errors. [rule:no-sql_7] Use params. [rule:] [rule:bad id]".to_string(),
        )]);
        assert_eq!(
            rule_ids(&guides).into_iter().collect::<Vec<_>>(),
            ["R1", "no-sql_7"]
        );
    }

    fn report() -> Report {
        Report {
            schema: "adlc.review-eval/1",
            base: "b".into(),
            head: "h".into(),
            outcome: Outcome::Pass,
            reasons: vec![],
            a: Score::default(),
            b: Score::default(),
            new_rules: vec![],
            lint_examples: vec![],
            cost_usd: 0.0,
        }
    }

    #[test]
    fn the_policy_blocks_security_drops_and_uncaught_new_rules() {
        let mut r = report();
        r.a.security = (6, 6);
        r.b.security = (5, 6);
        judge(&mut r, &["REVIEW.md".into()], 3, false);
        assert_eq!(r.outcome, Outcome::Block);
        let mut r = report();
        r.new_rules = vec!["R7".into()];
        judge(&mut r, &["REVIEW.md".into()], 3, false);
        assert_eq!(r.outcome, Outcome::Block);
        r.b.probes.insert("R7".into(), (1, 3));
        judge(&mut r, &["REVIEW.md".into()], 3, false);
        assert_eq!(r.outcome, Outcome::Pass);
    }

    #[test]
    fn the_policy_warns_beyond_noise_and_never_passes_rules_with_examples() {
        let mut r = report();
        r.a.bugs = (12, 12);
        r.b.bugs = (9, 12);
        judge(&mut r, &["REVIEW.md".into()], 3, false);
        assert_eq!(
            r.outcome,
            Outcome::Pass,
            "a drop of one trial's worth is noise"
        );
        r.b.bugs = (8, 12);
        judge(&mut r, &["REVIEW.md".into()], 3, false);
        assert_eq!(r.outcome, Outcome::Warn);
        let mut r = report();
        judge(
            &mut r,
            &[
                "REVIEW.md".into(),
                ".adlc/review-evals/x/expect.json".into(),
            ],
            3,
            false,
        );
        assert_eq!(r.outcome, Outcome::NeedsOwner);
        assert_eq!(r.exit_code(), 1);
        let mut r = report();
        judge(&mut r, &["REVIEW.md".into()], 3, true);
        assert_eq!(r.outcome, Outcome::Partial);
        assert_eq!(r.exit_code(), 1);
    }
}
