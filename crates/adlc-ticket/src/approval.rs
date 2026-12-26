use crate::{
    spec::{Section, Spec},
    ticket::{self, Decision},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
};

/// The text an approval covers: the human part of the spec, above the `---`
/// line, and the owner's decision answers. The Appendix is not covered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    pub intent: String,
    pub done_when: String,
    pub behavior_choices: String,
    pub out_of_scope: String,
    pub known_gaps: Option<String>,
    pub quality_repairs: Option<String>,
    pub changed_tests: Option<String>,
    pub outside_states: Option<String>,
    pub decisions: Vec<(String, String)>,
    /// Whether a `by: context` decision names a `specSection` link.
    pub linked_agreed: bool,
    /// The question of each decision, as (decision id, question) pairs. The owner reads it next
    /// to the answer. It is not in the digest, so it changes no approval.
    pub questions: Vec<(String, String)>,
    /// Core-owned ticket record. Only its binding fields enter the digest.
    pub retroactive: Option<Value>,
    /// The ticket's `tests` field: whether a failing test is required, and why
    /// not. `None` only when the covered plan was read without a ticket.
    pub tests: Option<Tests>,
    /// The planner's retractions of judgment signals, as (signal id, reason) pairs. Only a
    /// non-empty list enters the digest, so other approval digests stay unchanged.
    pub retractions: Vec<(String, String)>,
    /// The spec's evidence checks, as (outcome number, what the description records). Only a
    /// non-empty list enters the digest, so other approval digests stay unchanged.
    pub evidence: Vec<(usize, String)>,
    /// The spec's measurement checks, as (outcome number, `<pack>/<practice>`). Only a non-empty
    /// list enters the digest, so other approval digests stay unchanged.
    pub measures: Vec<(usize, String)>,
    /// The spec's practice sections, as (heading, text), in the order of the spec. Only a
    /// non-empty list enters the digest, so other approval digests stay unchanged.
    pub practices: Vec<(String, String)>,
}

/// The ticket's `tests.required` and `tests.skipReason`, as the owner approves them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tests {
    pub required: bool,
    pub skip_reason: Option<String>,
}

impl Tests {
    /// Reads the ticket's `tests` field. A missing field gives `None`.
    pub fn from_ticket(ticket: &Value) -> Option<Self> {
        let tests = ticket.get("tests")?;
        Some(Self {
            required: tests["required"] == true,
            skip_reason: tests["skipReason"].as_str().map(canonical),
        })
    }
    /// The two fields as the owner reads them, one per line.
    pub fn text(&self) -> String {
        format!(
            "Failing test required: {}\nSkip reason: {}",
            if self.required { "yes" } else { "no" },
            self.skip_reason
                .as_deref()
                .filter(|reason| !reason.is_empty())
                .unwrap_or("none")
        )
    }
}

/// The heading of the retractions in an approval request.
pub const RETRACTED: &str = "Retracted signals";

/// The heading of the evidence checks in an approval request.
pub const EVIDENCE: &str = "Checked in the pull request, not by a command";

/// The heading of the measurement checks in an approval request.
pub const MEASURES: &str = "Checked by a measurement, not by a command";

/// The approval schema that `Covered::hash` writes. Version 3 adds the
/// ticket's `tests` field to the digest.
pub const SCHEMA: &str = "adlc.approval/3";
/// The approval schema before `tests` entered the digest. Only an approval
/// made before the change may carry it.
pub const SCHEMA_V2: &str = "adlc.approval/2";

/// What a plan approval's evidence says about the current plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanVerdict {
    /// The approved digest covers the plan.
    Covers,
    /// The approved digest does not cover the plan.
    NotCovered,
    /// The evidence names an approval schema newer than this binary knows.
    /// The plan may be covered, but only a newer binary can tell.
    NewerSchema(String),
}

/// Compares a plan approval's evidence with `covered` (contract §10, "Approval
/// schema"). `legacy` is true for an approval made before schema 3 was
/// required; only then may a schema 2 digest cover the plan.
///
/// - No `approval-schema` entry: the schema 3 digest, or a legacy schema 2 digest.
/// - [`SCHEMA`]: the schema 3 digest only.
/// - [`SCHEMA_V2`]: a legacy schema 2 digest only.
/// - `adlc.approval/N` with N above 3: [`PlanVerdict::NewerSchema`].
/// - Anything else: not covered.
pub fn plan_verdict(
    evidence: &adlc_base::ApprovalEvidence<'_>,
    legacy: bool,
    covered: &Covered,
) -> PlanVerdict {
    let plan = evidence.plan;
    let covers = match evidence.schema {
        None => plan == covered.hash() || legacy && plan == covered.hash_v2(),
        Some(SCHEMA) => plan == covered.hash(),
        Some(SCHEMA_V2) => legacy && plan == covered.hash_v2(),
        Some(other) if is_newer_schema(other) => {
            return PlanVerdict::NewerSchema(other.to_owned());
        }
        Some(_) => false,
    };
    if covers {
        PlanVerdict::Covers
    } else {
        PlanVerdict::NotCovered
    }
}

/// `adlc.approval/N` with a plain decimal N above the current version.
fn is_newer_schema(schema: &str) -> bool {
    let current = SCHEMA
        .strip_prefix("adlc.approval/")
        .and_then(|n| n.parse::<u32>().ok())
        .unwrap_or(u32::MAX);
    schema
        .strip_prefix("adlc.approval/")
        .filter(|n| {
            !n.is_empty()
                && !n.starts_with('0')
                && n.len() <= 9
                && n.bytes().all(|b| b.is_ascii_digit())
        })
        .and_then(|n| n.parse::<u32>().ok())
        .is_some_and(|n| n > current)
}
#[derive(Debug)]
pub enum State {
    Approved,
    Ask { id: String, text: String },
    ChangeAsked,
}

pub struct Change {
    pub text: String,
    pub file: PathBuf,
}

/// Ends every approval request, so the owner knows what the approval leaves out.
pub const APPENDIX_NOTE: &str = "The Appendix, below the --- line in spec.md, says how the change is built. This approval does not cover it.";

/// Ends the approval reply text: the parts of the covered plan that the reply leaves out.
/// The full spec, which the reply links, holds them.
pub const NOT_SHOWN_NOTE: &str = "Not shown here: whether the change needs a failing test first, and the Appendix of the full spec, which says how the change is built. This approval does not cover the Appendix.";

/// The heading of the `Done when` outcomes that the planner added beyond the request
/// (contract §4, "Outcomes the planner adds").
pub const ADDED_BY_PLANNER: &str = "Added by the planning agent, not in your request";

/// The `Done when` outcomes split into the owner's outcomes and the outcomes that the
/// planner added, each without the planner's mark or a list marker. `None` when no outcome
/// has the mark, so the section shows as written.
pub fn split_added(done_when: &str) -> Option<(Vec<String>, Vec<String>)> {
    let items = crate::spec::items(done_when);
    if !items
        .iter()
        .any(|(_, text)| crate::spec::added_by_planner(text).is_some())
    {
        return None;
    }
    let mut asked = Vec::new();
    let mut added = Vec::new();
    for (_, text) in items {
        match crate::spec::added_by_planner(&text) {
            Some(text) => added.push(without_marker(&text).to_string()),
            None => asked.push(without_marker(&text).to_string()),
        }
    }
    Some((asked, added))
}

/// A list item's text without its `- `, `* `, `+ ` or `1. ` marker.
fn without_marker(text: &str) -> &str {
    let text = text.trim_start();
    if let Some(rest) = ["- ", "* ", "+ "]
        .iter()
        .find_map(|marker| text.strip_prefix(marker))
    {
        return rest.trim_start();
    }
    let digits = text.len() - text.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0
        && let Some(rest) = text[digits..]
            .strip_prefix(". ")
            .or_else(|| text[digits..].strip_prefix(") "))
    {
        return rest.trim_start();
    }
    text
}

/// The `Done when` section as the owner reads it: the outcomes that the planner added come
/// last, under [`ADDED_BY_PLANNER`], without the mark.
pub fn done_when_text(done_when: &str) -> String {
    match split_added(done_when) {
        None => done_when.to_string(),
        Some((asked, added)) => {
            let mut parts = Vec::new();
            if !asked.is_empty() {
                parts.push(list(&asked));
            }
            parts.push(format!("{ADDED_BY_PLANNER}:\n{}", list(&added)));
            parts.join("\n\n")
        }
    }
}

fn list(items: &[String]) -> String {
    items
        .iter()
        .map(|item| format!("- {item}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn change_id(now: &Covered) -> String {
    format!("change-{}", &now.hash()[7..19])
}

pub fn record_change(state_dir: &Path, now: &Covered, text: &str) -> io::Result<()> {
    std::fs::write(
        state_dir.join(format!("{}.txt", change_id(now))),
        text.as_bytes(),
    )
}

/// A change dispatch exists only for the currently rejected covered plan and
/// only after the owner has supplied the free-text change through the core.
pub fn planner_change(state_dir: &Path, now: &Covered, answers: &[(&str, &str)]) -> Option<Change> {
    let approval = id(now);
    let choice = answers.iter().rev().find(|(q, _)| *q == approval)?.1;
    if !choice.trim().eq_ignore_ascii_case("change")
        || request(state_dir, &approval).ok()?.hash() != now.hash()
    {
        return None;
    }
    let followup = change_id(now);
    let text = answers.iter().rev().find(|(q, _)| *q == followup)?.1;
    let file = state_dir.join(format!("{followup}.txt"));
    if std::fs::read(&file).ok()? != text.as_bytes() {
        return None;
    }
    Some(Change {
        text: text.into(),
        file,
    })
}
fn current(state_dir: &Path, id: &str, status: &str) -> io::Result<()> {
    ticket::write_json(
        &state_dir.join("current-approval.json"),
        &json!({"schema":"adlc.approval-current/1","id":id,"status":status}),
    )
}
/// A change remains authorized while its draft is being edited, even if the
/// draft no longer parses or no longer hashes to the rejected covered plan.
pub fn active_planner_change(state_dir: &Path, answers: &[(&str, &str)]) -> Option<Change> {
    let value: Value =
        serde_json::from_slice(&std::fs::read(state_dir.join("current-approval.json")).ok()?)
            .ok()?;
    if value["schema"] != "adlc.approval-current/1" || value["status"] != "change" {
        return None;
    }
    let covered = request(state_dir, value["id"].as_str()?).ok()?;
    planner_change(state_dir, &covered, answers)
}
/// Where a plan approval came from. `current-approval.json` records it as `source`
/// (contract §13), so the core can tell the agent who approved and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The owner's `adlc-next approve` in a terminal.
    Terminal,
    /// The owner's click on the chat approval prompt.
    Chat,
    /// The owner's own words in the chat approval prompt, read by the judge.
    ChatTyped,
    /// The owner's words in the chat, relayed by the agent.
    AgentRelayed,
    /// The owner's signed decision from another machine.
    Remote,
    /// The owner's `Approve plan` in the harness's native question prompt.
    Prompt,
    /// Express approval, which the owner's settings turn on.
    Express,
    /// The rules of the human gate policy.
    Policy,
    /// The model approver, for a gate that the owner's grant opens.
    Grant,
    /// The GitHub author of a retroactive run's pull request, settled automatically.
    Github,
    /// The simulated owner of an eval run.
    Eval,
    /// An opted-in leader chat, in the owner's place. Never the owner.
    Leader,
}

impl Origin {
    pub const ALL: [Self; 12] = [
        Self::Terminal,
        Self::Chat,
        Self::ChatTyped,
        Self::AgentRelayed,
        Self::Remote,
        Self::Prompt,
        Self::Express,
        Self::Policy,
        Self::Grant,
        Self::Github,
        Self::Eval,
        Self::Leader,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Chat => "chat",
            Self::ChatTyped => "chat-typed",
            Self::AgentRelayed => "agent-relayed",
            Self::Remote => "remote",
            Self::Prompt => "prompt",
            Self::Express => "express",
            Self::Policy => "policy",
            Self::Grant => "grant",
            Self::Github => "github",
            Self::Eval => "eval",
            Self::Leader => "leader",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|origin| origin.as_str() == text)
    }
}

/// Records that the covered plan is approved, and where the approval came from. The
/// record is not yet `told`: the agent has not seen a reply that names the approval.
pub fn record_approval(state_dir: &Path, now: &Covered, origin: Origin) -> io::Result<()> {
    ticket::write_json(
        &state_dir.join("current-approval.json"),
        &json!({"schema":"adlc.approval-current/1","id":id(now),"status":"approved","source":origin.as_str(),"told":false}),
    )
}

/// Marks the recorded approval as relayed words that the core could not check against the
/// owner's own messages: `ownerCheck` is `not-verified` (contract §13).
pub fn mark_not_verified(state_dir: &Path) -> io::Result<()> {
    let mut value =
        read_current(state_dir).ok_or_else(|| io::Error::other("no approval record"))?;
    value["ownerCheck"] = json!("not-verified");
    ticket::write_json(&state_dir.join("current-approval.json"), &value)
}

/// Whether the recorded approval is relayed words that the core could not check.
pub fn not_verified(state_dir: &Path) -> bool {
    read_current(state_dir)
        .is_some_and(|value| value["status"] == "approved" && value["ownerCheck"] == "not-verified")
}

/// An approval that `current-approval.json` records and that no reply has named yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Untold {
    pub id: String,
    pub origin: Origin,
}

/// The recorded approval that the agent has not been told about. A record without a
/// known `source`, or one already `told`, gives `None`.
pub fn untold(state_dir: &Path) -> Option<Untold> {
    let value = read_current(state_dir)?;
    if value["status"] != "approved" || value["told"] != false {
        return None;
    }
    Some(Untold {
        id: value["id"].as_str()?.to_owned(),
        origin: Origin::parse(value["source"].as_str()?)?,
    })
}

/// Marks the recorded approval `id` as told, so later replies do not repeat it.
pub fn mark_told(state_dir: &Path, id: &str) -> io::Result<()> {
    let Some(mut value) = read_current(state_dir) else {
        return Ok(());
    };
    if value["id"] != id || value["status"] != "approved" {
        return Ok(());
    }
    value["told"] = json!(true);
    ticket::write_json(&state_dir.join("current-approval.json"), &value)
}

fn read_current(state_dir: &Path) -> Option<Value> {
    let value: Value =
        serde_json::from_slice(&std::fs::read(state_dir.join("current-approval.json")).ok()?)
            .ok()?;
    (value["schema"] == "adlc.approval-current/1").then_some(value)
}

/// The digest of the Appendix checks that a plan approval freezes. It covers
/// each check's number and command, in number order, and nothing else.
pub fn checks_hash(spec: &Spec) -> String {
    let mut checks: Vec<_> = spec
        .checks()
        .into_iter()
        .map(|check| (check.number, check.command))
        .collect();
    checks.sort();
    let mut hash = Sha256::new();
    hash.update(b"adlc.approved-checks/1");
    hash.update(format!("{}:", checks.len()).as_bytes());
    for (number, command) in &checks {
        for text in [number.to_string().as_str(), command.as_str()] {
            hash.update(format!("{}:", text.len()).as_bytes());
            hash.update(text.as_bytes());
        }
    }
    // Only a spec with evidence checks adds this part, so other digests stay unchanged.
    let evidence = evidence_of(spec);
    if !evidence.is_empty() {
        hash.update(b"evidence:");
        hash.update(format!("{}:", evidence.len()).as_bytes());
        for (number, record) in &evidence {
            for text in [number.to_string().as_str(), record.as_str()] {
                hash.update(format!("{}:", text.len()).as_bytes());
                hash.update(text.as_bytes());
            }
        }
    }
    // Only a spec with measurement checks adds this part, so other digests stay unchanged.
    let measures = measures_of(spec);
    if !measures.is_empty() {
        hash.update(b"measure:");
        hash.update(format!("{}:", measures.len()).as_bytes());
        for (number, target) in &measures {
            for text in [number.to_string().as_str(), target.as_str()] {
                hash.update(format!("{}:", text.len()).as_bytes());
                hash.update(text.as_bytes());
            }
        }
    }
    format!("sha256:{}", adlc_base::lower_hex(&hash.finalize()))
}

/// The measurement checks of `spec`, as (outcome number, `<pack>/<practice>`), in number order.
pub fn measures_of(spec: &Spec) -> Vec<(usize, String)> {
    let mut measures: Vec<_> = spec
        .measure_checks()
        .into_iter()
        .map(|check| (check.number, check.target()))
        .collect();
    measures.sort();
    measures
}

/// The evidence checks of `spec`, as (outcome number, record), in number order.
pub fn evidence_of(spec: &Spec) -> Vec<(usize, String)> {
    let mut evidence: Vec<_> = spec
        .evidence_checks()
        .into_iter()
        .map(|check| (check.number, check.record))
        .collect();
    evidence.sort();
    evidence
}

/// One Appendix check that differs between the approved spec and the current spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckChange {
    pub number: usize,
    /// The command in the approved spec. `None` for a check that was added.
    pub approved: Option<String>,
    /// The command in the current spec. `None` for a check that was removed.
    pub current: Option<String>,
    /// The line of the check in the current spec. `None` for a check that was removed.
    pub line: Option<usize>,
}

/// Each Appendix check in `current` that differs from the checks in the
/// `approved` spec: the changed and added checks in spec order, then the removed
/// checks in number order.
pub fn check_changes(approved: &Spec, current: &Spec) -> Vec<CheckChange> {
    let frozen: std::collections::BTreeMap<_, _> = approved
        .checks()
        .into_iter()
        .map(|check| (check.number, check.command))
        .collect();
    let current = current.checks();
    let mut changes = Vec::new();
    for check in &current {
        let approved = frozen.get(&check.number);
        if approved == Some(&check.command) {
            continue;
        }
        changes.push(CheckChange {
            number: check.number,
            approved: approved.cloned(),
            current: Some(check.command.clone()),
            line: Some(check.line),
        });
    }
    for (number, approved) in &frozen {
        if !current.iter().any(|check| check.number == *number) {
            changes.push(CheckChange {
                number: *number,
                approved: Some(approved.clone()),
                current: None,
                line: None,
            });
        }
    }
    changes
}

/// Each Appendix check in `current` that differs from the checks in the
/// `approved` spec, which is the spec at the approval's plan commit.
pub fn changed_checks(approved: &Spec, current: &Spec) -> Vec<crate::Problem> {
    check_changes(approved, current)
        .into_iter()
        .map(|change| {
            let number = change.number;
            match (change.approved, change.current) {
                (Some(approved), Some(_)) => crate::spec::problem(
                    change.line,
                    format!(
                        "Check {number} changed after the owner approved the plan. The approved check is `{approved}`."
                    ),
                    format!(
                        "Restore Check {number}: `{approved}` under ### Checks in the Appendix, then call done."
                    ),
                ),
                (None, _) => crate::spec::problem(
                    change.line,
                    format!("Check {number} was added after the owner approved the plan."),
                    format!(
                        "Remove Check {number} from ### Checks in the Appendix, then call done."
                    ),
                ),
                (Some(approved), None) => crate::spec::problem(
                    None,
                    format!("Check {number} was removed after the owner approved the plan."),
                    format!(
                        "Restore Check {number}: `{approved}` under ### Checks in the Appendix, then call done."
                    ),
                ),
            }
        })
        .collect()
}

pub fn canonical(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<_> = text.lines().map(str::trim_end).collect();
    let start = lines
        .iter()
        .position(|line| !line.is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(start, |i| i + 1);
    lines[start..end].join("\n")
}

/// What the ticket's decisions add to the light path (contract §5, "Run levels").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightDecisions {
    /// A `by: context` decision names a `specSection`, so the run needs plan approval.
    pub linked_agreed: bool,
    /// The decisions do not keep a run off the light path: none, an owner answer with
    /// `owner-decision`, or only agreed decisions.
    pub allowed: bool,
}

/// Reports which decisions of a ticket count for the light path (contract §5,
/// "Run levels"). `owner_decision` is the `owner-decision` signal of the run.
pub fn light_decisions(decisions: &[Decision], owner_decision: bool) -> LightDecisions {
    LightDecisions {
        linked_agreed: decisions
            .iter()
            .any(|decision| decision.by == "context" && decision.spec_section.is_some()),
        allowed: decisions.is_empty()
            || owner_decision
            || decisions.iter().all(|decision| decision.by == "context"),
    }
}

pub fn covered(spec: &Spec, decisions: &[Decision]) -> Covered {
    let text = |section| canonical(spec.section(section).unwrap_or_default());
    Covered {
        intent: text(Section::Intent),
        done_when: text(Section::DoneWhen),
        behavior_choices: text(Section::BehaviorChoices),
        out_of_scope: text(Section::OutOfScope),
        known_gaps: spec.section(Section::KnownGaps).map(canonical),
        quality_repairs: spec.section(Section::QualityRepairs).map(canonical),
        changed_tests: spec.section(Section::ChangedTests).map(canonical),
        outside_states: spec.section(Section::OutsideStates).map(canonical),
        decisions: decisions
            .iter()
            .map(|d| (d.id.clone(), d.answer.clone()))
            .collect(),
        linked_agreed: light_decisions(decisions, false).linked_agreed,
        questions: decisions
            .iter()
            .filter(|d| !d.question.trim().is_empty())
            .map(|d| (d.id.clone(), d.question.clone()))
            .collect(),
        retroactive: None,
        tests: None,
        retractions: Vec::new(),
        evidence: evidence_of(spec),
        measures: measures_of(spec),
        practices: spec
            .practice_sections()
            .iter()
            .map(|section| (section.heading.clone(), canonical(&section.body)))
            .collect(),
    }
    .normalized()
}

/// The ticket's `retractions` as (signal id, reason) pairs.
pub fn retractions(ticket: &Value) -> Vec<(String, String)> {
    ticket["retractions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            (
                entry["id"].as_str().unwrap_or_default().to_string(),
                entry["reason"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// Includes the core-owned retroactive binding when the ticket has one.
pub fn covered_ticket(spec: &Spec, ticket: &Value) -> Covered {
    let mut result = covered(spec, &ticket::decisions(ticket));
    result.retroactive = ticket.get("retroactive").cloned();
    result.tests = Tests::from_ticket(ticket);
    result.retractions = retractions(ticket);
    result
}

impl Covered {
    pub(crate) fn normalized(&self) -> Self {
        let mut decisions: Vec<_> = self
            .decisions
            .iter()
            .map(|(id, answer)| (id.clone(), canonical(answer)))
            .collect();
        decisions.sort_by(|a, b| a.0.cmp(&b.0));
        Self {
            intent: canonical(&self.intent),
            done_when: canonical(&self.done_when),
            behavior_choices: canonical(&self.behavior_choices),
            out_of_scope: canonical(&self.out_of_scope),
            known_gaps: self.known_gaps.as_deref().map(canonical),
            quality_repairs: self.quality_repairs.as_deref().map(canonical),
            changed_tests: self.changed_tests.as_deref().map(canonical),
            outside_states: self.outside_states.as_deref().map(canonical),
            decisions,
            linked_agreed: self.linked_agreed,
            questions: {
                let mut questions: Vec<_> = self
                    .questions
                    .iter()
                    .map(|(id, question)| (id.clone(), canonical(question)))
                    .collect();
                questions.sort_by(|a, b| a.0.cmp(&b.0));
                questions
            },
            retroactive: self.retroactive.clone(),
            tests: self.tests.as_ref().map(|tests| Tests {
                required: tests.required,
                skip_reason: tests.skip_reason.as_deref().map(canonical),
            }),
            retractions: {
                let mut retractions: Vec<_> = self
                    .retractions
                    .iter()
                    .map(|(id, reason)| (id.clone(), canonical(reason)))
                    .collect();
                retractions.sort();
                retractions
            },
            evidence: {
                let mut evidence: Vec<_> = self
                    .evidence
                    .iter()
                    .map(|(number, record)| (*number, canonical(record)))
                    .collect();
                evidence.sort();
                evidence
            },
            measures: {
                let mut measures = self.measures.clone();
                measures.sort();
                measures
            },
            practices: self
                .practices
                .iter()
                .map(|(heading, body)| (heading.clone(), canonical(body)))
                .collect(),
        }
    }
    /// The evidence checks as the owner reads them, one per line.
    pub fn evidence_text(&self) -> String {
        self.normalized()
            .evidence
            .iter()
            .map(|(number, record)| format!("- Done when {number}: {record}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
    /// The measurement checks as the owner reads them, one per line.
    pub fn measures_text(&self) -> String {
        self.normalized()
            .measures
            .iter()
            .map(|(number, target)| format!("- Done when {number}: measure {target}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
    /// The question of decision `id`, on one line, when the covered plan knows it.
    pub fn question(&self, id: &str) -> Option<String> {
        self.questions
            .iter()
            .find(|(question_id, _)| question_id == id)
            .map(|(_, question)| question.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|question| !question.is_empty())
    }
    /// The decisions as the owner reads them, one list item each: the question, then the
    /// answer in bold. An answer of more than one line follows the question on indented lines.
    /// A decision without a known question shows its answer alone. No item shows an id.
    pub fn decision_lines(&self) -> Vec<String> {
        self.decisions
            .iter()
            .map(|(id, answer)| {
                let answer = answer.trim();
                let lines: Vec<&str> = answer
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect();
                match (self.question(id), lines.as_slice()) {
                    (Some(question), [one]) => format!("- {question}: **{one}**"),
                    (Some(question), _) => format!(
                        "- {question}:\n{}",
                        lines
                            .iter()
                            .map(|line| format!("  **{line}**"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ),
                    (None, _) => format!("- {answer}"),
                }
            })
            .collect()
    }
    /// The retractions as the owner reads them, one per line.
    pub fn retractions_text(&self) -> String {
        self.normalized()
            .retractions
            .iter()
            .map(|(id, reason)| format!("- `{id}`: {reason}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
    /// The human sections in spec order, with their headings.
    pub fn sections(&self) -> [(&'static str, &str); 8] {
        [
            (Section::Intent.name(), &self.intent),
            (Section::DoneWhen.name(), &self.done_when),
            (Section::BehaviorChoices.name(), &self.behavior_choices),
            (Section::OutOfScope.name(), &self.out_of_scope),
            (
                Section::KnownGaps.name(),
                self.known_gaps.as_deref().unwrap_or_default(),
            ),
            (
                Section::QualityRepairs.name(),
                self.quality_repairs.as_deref().unwrap_or_default(),
            ),
            (
                Section::ChangedTests.name(),
                self.changed_tests.as_deref().unwrap_or_default(),
            ),
            (
                Section::OutsideStates.name(),
                self.outside_states.as_deref().unwrap_or_default(),
            ),
        ]
    }
    pub fn changed_test_paths(&self) -> impl Iterator<Item = &str> {
        self.changed_test_entries().map(|(path, _)| path)
    }

    /// Paths and reasons from the covered spec, in the owner's reading order.
    pub fn changed_test_entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.changed_tests
            .as_deref()
            .unwrap_or_default()
            .lines()
            .filter_map(crate::spec::changed_test_entry)
    }
    /// All covered text, as the owner reads it. An empty section is left out.
    pub fn text(&self) -> String {
        let now = self.normalized();
        let mut text = String::new();
        for (name, body) in now.sections() {
            if !body.is_empty() {
                text.push_str(&format!(
                    "## {name}
{body}

"
                ));
            }
        }
        for (heading, body) in &now.practices {
            text.push_str(&format!("## {heading}\n{body}\n\n"));
        }
        for (id, answer) in &now.decisions {
            text.push_str(&format!(
                "Decision {id}
{answer}

"
            ));
        }
        if let Some(tests) = &now.tests {
            text.push_str(&format!("## Tests\n{}\n\n", tests.text()));
        }
        if !now.evidence.is_empty() {
            text.push_str(&format!("## {EVIDENCE}\n{}\n\n", now.evidence_text()));
        }
        if !now.measures.is_empty() {
            text.push_str(&format!("## {MEASURES}\n{}\n\n", now.measures_text()));
        }
        if !now.retractions.is_empty() {
            text.push_str(&format!("## {RETRACTED}\n{}\n\n", now.retractions_text()));
        }
        let existing = now.retroactive_text();
        if !existing.is_empty() {
            text.push_str(&existing);
            text.push_str("\n\n");
        }
        text.push_str(APPENDIX_NOTE);
        text
    }
    /// The covered plan as the approval reply text shows it, once: each covered section
    /// that holds anything and the decision answers, without the `Tests` section and
    /// without ids. [`NOT_SHOWN_NOTE`] ends it.
    pub fn reply_text(&self) -> String {
        let now = self.normalized();
        let mut blocks = Vec::new();
        let existing = now.retroactive_text();
        if !existing.is_empty() {
            blocks.push(existing);
        }
        for (name, body) in now.sections() {
            if body.trim().is_empty() {
                continue;
            }
            match (name == Section::DoneWhen.name())
                .then(|| split_added(body))
                .flatten()
            {
                Some((asked, added)) => {
                    if !asked.is_empty() {
                        blocks.push(format!("## {name}\n{}", list(&asked)));
                    }
                    blocks.push(format!("## {ADDED_BY_PLANNER}\n{}", list(&added)));
                }
                None => blocks.push(format!("## {name}\n{}", body.trim())),
            }
        }
        for (heading, body) in &now.practices {
            blocks.push(format!("## {heading}\n{body}"));
        }
        if !now.decisions.is_empty() {
            blocks.push(format!("## Decisions\n{}", now.decision_lines().join("\n")));
        }
        if !now.evidence.is_empty() {
            blocks.push(format!("## {EVIDENCE}\n{}", now.evidence_text()));
        }
        if !now.measures.is_empty() {
            blocks.push(format!("## {MEASURES}\n{}", now.measures_text()));
        }
        if !now.retractions.is_empty() {
            blocks.push(format!("## {RETRACTED}\n{}", now.retractions_text()));
        }
        blocks.push(NOT_SHOWN_NOTE.into());
        blocks.join("\n\n")
    }
    /// The approval digest under the current schema, [`SCHEMA`].
    pub fn hash(&self) -> String {
        self.digest(SCHEMA)
    }
    /// The digest under [`SCHEMA_V2`], which leaves out `tests`. The gate
    /// reads it only for an approval made before version 3 existed.
    pub fn hash_v2(&self) -> String {
        self.digest(SCHEMA_V2)
    }
    fn digest(&self, schema: &str) -> String {
        let normalized = self.normalized();
        let mut hash = Sha256::new();
        hash.update(schema.as_bytes());
        let mut field = |text: &str| {
            hash.update(format!("{}:", text.len()).as_bytes());
            hash.update(text.as_bytes());
        };
        for (_, body) in normalized.sections().into_iter().take(4) {
            field(body);
        }
        for (id, answer) in &normalized.decisions {
            field(id);
            field(answer);
        }
        // Omit the part entirely for older and normal-run approvals.
        if let Some(gaps) = &normalized.known_gaps {
            field("known-gaps");
            field(gaps);
        }
        if let Some(repairs) = &normalized.quality_repairs {
            field("quality-repairs");
            field(repairs);
        }
        if let Some(tests) = &normalized.changed_tests {
            field("changed-tests");
            field(tests);
        }
        if let Some(states) = &normalized.outside_states {
            field("outside-states");
            field(states);
        }
        if let Some(work) = &normalized.retroactive {
            field("retroactive");
            for key in ["base", "head", "patchId"] {
                field(work[key].as_str().unwrap_or_default());
            }
            field(work["owner"]["kind"].as_str().unwrap_or_default());
            field(&work["commitCount"].to_string());
            field(&work["owner"]["pullRequest"]["number"].to_string());
            field(work["owner"]["reason"].as_str().unwrap_or_default());
            let mut logins: Vec<_> = work["owner"]["approvers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["login"].as_str())
                .collect();
            logins.sort_unstable();
            field(&logins.len().to_string());
            for login in logins {
                field(login);
            }
            field(work["intent"]["source"].as_str().unwrap_or_default());
        }
        if schema != SCHEMA_V2
            && let Some(tests) = &normalized.tests
        {
            field("tests");
            field(if tests.required {
                "required"
            } else {
                "not-required"
            });
            match &tests.skip_reason {
                Some(reason) => {
                    field("skip-reason");
                    field(reason);
                }
                None => field("no-skip-reason"),
            }
        }
        // Only a run with retractions adds this part (contract §5, "Retracting a judgment signal").
        if schema != SCHEMA_V2 && !normalized.retractions.is_empty() {
            field("retractions");
            field(&normalized.retractions.len().to_string());
            for (id, reason) in &normalized.retractions {
                field(id);
                field(reason);
            }
        }
        // Only a spec with evidence checks adds this part (contract §4, "Evidence checks").
        if schema != SCHEMA_V2 && !normalized.evidence.is_empty() {
            field("evidence");
            field(&normalized.evidence.len().to_string());
            for (number, record) in &normalized.evidence {
                field(&number.to_string());
                field(record);
            }
        }
        // Only a spec with measurement checks adds this part (contract §4, "Measurement checks").
        if schema != SCHEMA_V2 && !normalized.measures.is_empty() {
            field("measures");
            field(&normalized.measures.len().to_string());
            for (number, target) in &normalized.measures {
                field(&number.to_string());
                field(target);
            }
        }
        // Only a spec with practice sections adds this part (contract §4, "Practice sections").
        if schema != SCHEMA_V2 && !normalized.practices.is_empty() {
            field("practices");
            field(&normalized.practices.len().to_string());
            for (heading, body) in &normalized.practices {
                field(heading);
                field(body);
            }
        }
        format!("sha256:{}", adlc_base::lower_hex(&hash.finalize()))
    }
    fn json(&self) -> Value {
        let mut value = json!({"intent":self.intent,"doneWhen":self.done_when,"behaviorChoices":self.behavior_choices,"outOfScope":self.out_of_scope,"decisions":self.decisions});
        if let Some(gaps) = &self.known_gaps {
            value["knownGaps"] = json!(gaps);
        }
        if let Some(repairs) = &self.quality_repairs {
            value["qualityRepairs"] = json!(repairs);
        }
        if let Some(tests) = &self.changed_tests {
            value["changedTests"] = json!(tests);
        }
        if let Some(states) = &self.outside_states {
            value["outsideStates"] = json!(states);
        }
        if let Some(work) = &self.retroactive {
            value["retroactive"] = work.clone();
        }
        if let Some(tests) = &self.tests {
            value["tests"] = json!({"required":tests.required,"skipReason":tests.skip_reason});
        }
        if !self.retractions.is_empty() {
            value["retractions"] = json!(self.retractions);
        }
        if !self.evidence.is_empty() {
            value["evidence"] = json!(self.evidence);
        }
        if !self.measures.is_empty() {
            value["measures"] = json!(self.measures);
        }
        if !self.practices.is_empty() {
            value["practices"] = json!(self.practices);
        }
        if !self.questions.is_empty() {
            value["questions"] = json!(self.questions);
        }
        value
    }
    fn from_json(value: &Value) -> io::Result<Self> {
        let invalid = || {
            io::Error::other(
                "Invalid approval request. Restore the run's approval files before continuing.",
            )
        };
        let text = |key: &str| value[key].as_str().map(String::from).ok_or_else(invalid);
        Ok(Self {
            intent: text("intent")?,
            done_when: text("doneWhen")?,
            behavior_choices: text("behaviorChoices")?,
            out_of_scope: text("outOfScope")?,
            known_gaps: value
                .get("knownGaps")
                .map(|_| text("knownGaps"))
                .transpose()?,
            quality_repairs: value
                .get("qualityRepairs")
                .map(|_| text("qualityRepairs"))
                .transpose()?,
            changed_tests: value
                .get("changedTests")
                .map(|_| text("changedTests"))
                .transpose()?,
            outside_states: value
                .get("outsideStates")
                .map(|_| text("outsideStates"))
                .transpose()?,
            decisions: value["decisions"]
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .map(|entry| {
                    let pair = entry
                        .as_array()
                        .filter(|p| p.len() == 2)
                        .ok_or_else(invalid)?;
                    Ok((
                        pair[0].as_str().ok_or_else(invalid)?.into(),
                        pair[1].as_str().ok_or_else(invalid)?.into(),
                    ))
                })
                .collect::<io::Result<_>>()?,
            linked_agreed: false,
            // Shown text only: a request saved without it still reads.
            questions: value["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    let pair = entry.as_array().filter(|p| p.len() == 2)?;
                    Some((pair[0].as_str()?.into(), pair[1].as_str()?.into()))
                })
                .collect(),
            retroactive: value.get("retroactive").cloned(),
            tests: match value.get("tests") {
                None => None,
                Some(tests) => Some(Tests {
                    required: tests["required"].as_bool().ok_or_else(invalid)?,
                    skip_reason: match &tests["skipReason"] {
                        Value::Null => None,
                        reason => Some(reason.as_str().ok_or_else(invalid)?.into()),
                    },
                }),
            },
            retractions: match value.get("retractions") {
                None => Vec::new(),
                Some(list) => list
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .map(|entry| {
                        let pair = entry
                            .as_array()
                            .filter(|p| p.len() == 2)
                            .ok_or_else(invalid)?;
                        Ok((
                            pair[0].as_str().ok_or_else(invalid)?.into(),
                            pair[1].as_str().ok_or_else(invalid)?.into(),
                        ))
                    })
                    .collect::<io::Result<_>>()?,
            },
            evidence: match value.get("evidence") {
                None => Vec::new(),
                Some(list) => list
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .map(|entry| {
                        let pair = entry
                            .as_array()
                            .filter(|p| p.len() == 2)
                            .ok_or_else(invalid)?;
                        Ok((
                            pair[0]
                                .as_u64()
                                .and_then(|n| usize::try_from(n).ok())
                                .ok_or_else(invalid)?,
                            pair[1].as_str().ok_or_else(invalid)?.into(),
                        ))
                    })
                    .collect::<io::Result<_>>()?,
            },
            measures: match value.get("measures") {
                None => Vec::new(),
                Some(list) => list
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .map(|entry| {
                        let pair = entry
                            .as_array()
                            .filter(|p| p.len() == 2)
                            .ok_or_else(invalid)?;
                        Ok((
                            pair[0]
                                .as_u64()
                                .and_then(|n| usize::try_from(n).ok())
                                .ok_or_else(invalid)?,
                            pair[1].as_str().ok_or_else(invalid)?.into(),
                        ))
                    })
                    .collect::<io::Result<_>>()?,
            },
            practices: match value.get("practices") {
                None => Vec::new(),
                Some(list) => list
                    .as_array()
                    .ok_or_else(invalid)?
                    .iter()
                    .map(|entry| {
                        let pair = entry
                            .as_array()
                            .filter(|p| p.len() == 2)
                            .ok_or_else(invalid)?;
                        Ok((
                            pair[0].as_str().ok_or_else(invalid)?.into(),
                            pair[1].as_str().ok_or_else(invalid)?.into(),
                        ))
                    })
                    .collect::<io::Result<_>>()?,
            },
        })
    }

    pub fn retroactive_text(&self) -> String {
        let Some(work) = &self.retroactive else {
            return String::new();
        };
        let short = |key| {
            work[key]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(12)
                .collect::<String>()
        };
        let owner = &work["owner"];
        let owner_line = if owner["kind"] == "pr-approvers" {
            let mut logins: Vec<_> = owner["approvers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["login"].as_str())
                .collect();
            logins.sort_unstable();
            format!(
                "Owner: approved on GitHub by {} at {}, pull request #{} (recorded by the run, not checked).",
                logins.join(", "),
                short("head"),
                owner["pullRequest"]["number"]
            )
        } else {
            let reason = match owner["reason"].as_str().unwrap_or_default() {
                "no-token" => "no GitHub token was available",
                "no-github-origin" => "origin was not a GitHub repository",
                "head-not-pushed" => "the head was not pushed to GitHub",
                "no-open-pull-request" => "no open pull request when the run started",
                "several-pull-requests" => "several pull requests matched the branch",
                "too-many-reviews" => "the pull request had too many reviews to read",
                "no-approval-of-head" => "no person approved this head on GitHub",
                _ => "GitHub could not be read",
            };
            format!("Owner: the person who ran it ({reason}).")
        };
        let intent = match work["intent"]["source"].as_str().unwrap_or_default() {
            "request" => "your request",
            "pull-request" => "the pull request description",
            "commits" => "the commit messages",
            _ => "the owner's answer",
        };
        format!(
            "Base: {}\nHead: {}\nCommits: {}\n{owner_line}\nIntent: from {intent}.",
            short("base"),
            short("head"),
            work["commitCount"]
        )
    }
}

pub fn diff(before: &Covered, after: &Covered) -> String {
    crate::diff::covered(before, after)
}
fn id(now: &Covered) -> String {
    format!("approval-{}", &now.hash()[7..19])
}
fn request_path(state_dir: &Path, id: &str) -> Option<PathBuf> {
    let suffix = id.strip_prefix("approval-")?;
    (suffix.len() == 12 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| state_dir.join("approvals").join(format!("{suffix}.json")))
}
fn request(state_dir: &Path, id: &str) -> io::Result<Covered> {
    let path = request_path(state_dir, id)
        .ok_or_else(|| io::Error::other("Invalid approval id. Ask for a new approval."))?;
    let value: Value =
        serde_json::from_str(&std::fs::read_to_string(path)?).map_err(io::Error::other)?;
    let covered = Covered::from_json(&value["covered"])?;
    // A request saved before schema 3 has no schema field and a version 2
    // hash. It stays readable, so the next request can show what changed,
    // but its hash never equals a current one, so it approves nothing.
    let hash = match value.get("schema") {
        None => covered.hash_v2(),
        Some(schema) if schema == SCHEMA => covered.hash(),
        Some(_) => {
            return Err(io::Error::other(
                "Unknown approval request schema. Restore the run's approval request before continuing.",
            ));
        }
    };
    if value["hash"] != hash || format!("approval-{}", &hash[7..19]) != id {
        return Err(io::Error::other(
            "Approval hash mismatch. Restore the run's approval request before continuing.",
        ));
    }
    Ok(covered)
}

/// What changed in the covered plan since the approval request with digest `digest`, as
/// the next approval request shows it. When that request is not saved or cannot be read,
/// the whole covered text.
pub fn changes_since(state_dir: &Path, digest: &str, now: &Covered) -> String {
    let now = now.normalized();
    digest
        .get(7..19)
        .and_then(|suffix| request(state_dir, &format!("approval-{suffix}")).ok())
        .map_or_else(|| now.reply_text(), |before| diff(&before, &now))
}

/// An older request may have the same chat rendering as the current request.
/// Let the caller rule out that ambiguity without changing the covered digest.
pub fn any_other_request(
    state_dir: &Path,
    current_id: &str,
    matches: impl Fn(&Covered) -> bool,
) -> io::Result<bool> {
    for entry in std::fs::read_dir(state_dir.join("approvals"))? {
        let name = entry?.file_name();
        let Some(suffix) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        let id = format!("approval-{suffix}");
        if id != current_id
            && request_path(state_dir, &id).is_some()
            && matches(&request(state_dir, &id)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn holds(state_dir: &Path, now: &Covered, answers: &[(&str, &str)]) -> bool {
    let id = id(now);
    answers
        .iter()
        .rev()
        .find(|(question, _)| *question == id)
        .is_some_and(|(_, answer)| answer.trim().eq_ignore_ascii_case("approve"))
        && request(state_dir, &id).is_ok_and(|saved| saved.hash() == now.hash())
}

pub fn decide(state_dir: &Path, now: &Covered, answers: &[(&str, &str)]) -> io::Result<State> {
    if holds(state_dir, now, answers) {
        // Keep the record of this approval, with its source, when it already has one.
        if !read_current(state_dir)
            .is_some_and(|value| value["id"] == id(now) && value["status"] == "approved")
        {
            current(state_dir, &id(now), "approved")?;
        }
        return Ok(State::Approved);
    }
    let id = id(now);
    if answers
        .iter()
        .rev()
        .find(|(q, _)| *q == id)
        .is_some_and(|(_, a)| a.trim().eq_ignore_ascii_case("change"))
    {
        current(state_dir, &id, "change")?;
        return Ok(State::ChangeAsked);
    }
    let previous = ["approve", "change"].into_iter().find_map(|choice| {
        answers
            .iter()
            .rev()
            .find(|(q, a)| q.starts_with("approval-") && a.trim().eq_ignore_ascii_case(choice))
            .map(|(q, _)| *q)
    });
    let now = now.normalized();
    // A request saved before the covered text changed shape cannot be read.
    // Then show the full text: the owner reads more, never less.
    let text = match previous.map(|previous| request(state_dir, previous)) {
        Some(Ok(before)) => format!("{}\n{NOT_SHOWN_NOTE}", diff(&before, &now)),
        _ => now.reply_text(),
    };
    let path = request_path(state_dir, &id).expect("hash ids are safe filenames");
    std::fs::create_dir_all(path.parent().unwrap())?;
    match request(state_dir, &id) {
        Ok(saved) if saved.hash() == now.hash() => {}
        Ok(_) => {
            return Err(io::Error::other(
                "Approval id collision. Ask the owner to start a new run.",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => ticket::write_json(
            &path,
            &json!({"schema":SCHEMA,"hash":now.hash(),"covered":now.json()}),
        )?,
        Err(e) => return Err(e),
    }
    current(state_dir, &id, "ask")?;
    Ok(State::Ask { id, text })
}
