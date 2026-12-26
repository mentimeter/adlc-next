//! The `humanGates` section of `.adlc/config.json` and of the organisation policy
//! (contract §12, "Repository humanGates"). The rules settle a gate whose value is
//! `policy`. A run that holds a valid grant (see [`crate::grants`]) settles a `grant`
//! gate that the grant names; without one, a `grant` gate behaves as `person`.
use adlc_paths::config::{ConfigError, relative_pattern};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The section's key in `.adlc/config.json` and in the policy file.
pub const KEY: &str = "humanGates";

/// The gate that a change to the policy itself needs. It is always `person`.
pub const POLICY_CHANGE: &str = "policyChange";
/// Instruction document changes always need a person's plan approval.
pub const INSTRUCTION_APPROVAL: &str = "planApproval.instruction-change";

/// The gates that every level keeps at `person` unless the section names them.
const ADJUSTABLE_FLOOR: &[&str] = &[TRUST_ROOT, "waiver", "reviewDecision"];

/// Gate names that older files may still hold. They parse, as a gate and as a grant scope, and
/// change nothing. `doctor` names them as obsolete.
pub const OBSOLETE_GATES: &[&str] = &["refreeze"];

/// The plan-approval gate of a plan that has a `## Changed tests` section.
pub const CHANGED_TESTS_APPROVAL: &str = "planApproval.changed-tests";
/// The plan-approval gate of a plan that has an `## Outside states` section.
pub const OUTSIDE_STATES_APPROVAL: &str = "planApproval.outside-states";

/// The low-risk gates: `standard` and `autonomous` let the rules settle them.
const LOW_RISK: &[&str] = &[
    "questions",
    "planApproval.unclear-request",
    "handover",
    "planApproval.owner-decision",
    CHANGED_TESTS_APPROVAL,
    OUTSIDE_STATES_APPROVAL,
];

/// The plan-approval gate of a retroactive run. The GitHub author of the run's pull request
/// settles it automatically (see [`github_approval`]).
pub const RETROACTIVE: &str = "planApproval.retroactive";

/// The risky gates: only `autonomous` lets a run settle them, and only with a person's grant.
const RISKY: &[&str] = &[
    "planApproval.existing-test-change",
    RETROACTIVE,
    "planApproval.sensitive-code",
    "waiverNotBuilt",
];

const MAX_GRANT_KEYS: usize = 20;
const MAX_PATH_RULES: usize = 50;

/// How much a level lets a run settle without a person, in increasing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Strict,
    Standard,
    Autonomous,
}

impl Level {
    const ALL: [Self; 3] = [Self::Strict, Self::Standard, Self::Autonomous];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Standard => "standard",
            Self::Autonomous => "autonomous",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == text)
    }
}

/// The kind of a gate, which sets its preset and its cap.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    LowRisk,
    Risky,
    /// The adjustable floor, with plan approval for a trust-root change.
    Floor,
    /// `policyChange`.
    Fixed,
}

fn kind(gate: &str) -> Kind {
    if matches!(gate, POLICY_CHANGE | INSTRUCTION_APPROVAL) {
        Kind::Fixed
    } else if LOW_RISK.contains(&gate) {
        Kind::LowRisk
    } else if RISKY.contains(&gate) {
        Kind::Risky
    } else {
        Kind::Floor
    }
}

/// The value that `level` gives a gate that the section does not name.
pub fn preset(level: Level, gate: &str) -> GateValue {
    match (kind(gate), level) {
        (Kind::LowRisk, Level::Standard | Level::Autonomous) => GateValue::Policy,
        (Kind::Risky, Level::Autonomous) => GateValue::Grant,
        _ => GateValue::Person,
    }
}

/// The highest value that `max` lets a gate reach. A named floor gate can reach `grant`
/// under `autonomous`, as a risky gate can. `ownershipChange` alone can reach `policy`
/// under `autonomous`, and only from the repository's own section (see [`effective`]).
pub fn cap(max: Level, gate: &str) -> GateValue {
    if gate == OWNERSHIP_CHANGE && max == Level::Autonomous {
        return GateValue::Policy;
    }
    match (kind(gate), max) {
        (Kind::LowRisk, Level::Standard | Level::Autonomous) => GateValue::Policy,
        (Kind::Risky | Kind::Floor, Level::Autonomous) => GateValue::Grant,
        _ => GateValue::Person,
    }
}

/// Who may settle a gate, in increasing order of automation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GateValue {
    /// A person settles the gate.
    Person,
    /// The run settles it when a person granted the run; otherwise a person does.
    Grant,
    /// The rules settle it.
    Policy,
}

impl GateValue {
    const ALL: [Self; 3] = [Self::Person, Self::Grant, Self::Policy];
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Grant => "grant",
            Self::Policy => "policy",
        }
    }
    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.as_str() == text)
    }
}

/// One `paths` entry: changes under these paths need at most this gate value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PathGate {
    pub paths: Vec<String>,
    pub gate: GateValue,
}

/// A parsed `humanGates` section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HumanGates {
    pub level: Option<Level>,
    pub max: Option<Level>,
    /// Gate names with their values, in the order of the file.
    pub gates: Vec<(String, GateValue)>,
    pub paths: Vec<PathGate>,
    pub floor_paths: Vec<String>,
    pub grant_keys: Vec<String>,
    pub on_person_needed: Option<OnPersonNeeded>,
    /// `remoteApproval: "required"`: every person plan approval must come from a remote
    /// decision that an owner key signed (contract §10, "Remote approvals").
    pub remote_approval_required: Option<bool>,
    /// `ownerCountersign: "required"` or `"off"`: whether the gate certifies a chain only
    /// with the owner's countersignature of its closing statement (contract §10, "Owner
    /// countersignature").
    pub owner_countersign: Option<bool>,
    /// `promptApproval: "allowed"` or `"off"`: whether a person may approve a plan through
    /// the harness's native question prompt (contract §10, "Prompt approvals").
    pub prompt_approval: Option<bool>,
    /// Keys that older files may still hold, such as `promptRefreeze` and `gates.refreeze`.
    /// They parse and change nothing.
    pub obsolete: Vec<String>,
    /// `proxyAnswers: "allowed"` or `"off"`: whether a relayed proxy answer may settle a
    /// planner question in this repository's dogfood runs (contract §12, "Proxy answers").
    pub proxy_answers: Option<bool>,
    /// `leaderAnswers: "allowed"` or `"off"`: whether a leader chat may answer the waits of
    /// a child run after the owner's own opt-in (contract §12, "Leader answers").
    pub leader_answers: Option<bool>,
    /// `chatApproval: "allowed"` or `"off"`: whether the agent may relay the owner's chat
    /// approval of a plan under an adapter without its own chat approval, such as Claude
    /// Code (contract §8, "Plan approval in the chat under Claude Code"). Unset means allowed.
    pub chat_approval: Option<bool>,
}

/// What a run does when a human gate needs a person: wait for the person's answer, or
/// stop the run, for example in an unattended run without a grant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OnPersonNeeded {
    #[default]
    Wait,
    Stop,
}

/// Plan approval for a trust-root change. It belongs to the floor.
const TRUST_ROOT_APPROVAL: &str = "planApproval.trust-root-change";

/// Plan approval for `ownership-change`, a change to CODEOWNERS files only. It belongs to
/// the adjustable floor, as [`TRUST_ROOT_APPROVAL`] does.
pub const OWNERSHIP_CHANGE: &str = "ownershipChange";

/// Every gate name, in the order that the table shows them: low-risk, risky, then the floor.
pub fn gate_names() -> Vec<String> {
    LOW_RISK
        .iter()
        .chain(RISKY)
        .chain(&[TRUST_ROOT_APPROVAL, OWNERSHIP_CHANGE])
        .chain(ADJUSTABLE_FLOOR)
        .chain(&[INSTRUCTION_APPROVAL, POLICY_CHANGE])
        .map(|name| name.to_string())
        .collect()
}

fn fix(key: &str, expected: &str) -> ConfigError {
    ConfigError {
        message: format!(
            ".adlc/config.json or the policy file: set {KEY}.{key} to {expected}, or remove it."
        ),
    }
}

fn level(value: &Value, key: &str) -> Result<Level, ConfigError> {
    value
        .as_str()
        .and_then(Level::parse)
        .ok_or_else(|| fix(key, "strict, standard or autonomous"))
}

fn gate_value(value: &Value, key: &str) -> Result<GateValue, ConfigError> {
    value
        .as_str()
        .and_then(GateValue::parse)
        .ok_or_else(|| fix(key, "person, grant or policy"))
}

fn patterns(value: &Value, key: &str, nonempty: bool) -> Result<Vec<String>, ConfigError> {
    let list = value
        .as_array()
        .filter(|list| !nonempty || !list.is_empty())
        .ok_or_else(|| fix(key, "a list of repository-relative path globs"))?;
    list.iter()
        .map(|item| {
            let pattern = item
                .as_str()
                .ok_or_else(|| fix(key, "a list of repository-relative path globs"))?;
            relative_pattern(pattern).map_err(|error| ConfigError {
                message: format!("{} The key is {KEY}.{key}.", error.message),
            })?;
            Ok(pattern.to_string())
        })
        .collect()
}

impl HumanGates {
    /// Reads `humanGates` from a parsed config or policy object. A missing section is `None`.
    pub fn from_config(config: &Value) -> Result<Option<Self>, ConfigError> {
        let Some(section) = config.get(KEY) else {
            return Ok(None);
        };
        let fields = section.as_object().ok_or_else(|| {
            fix(
                "",
                "an object with level, max, gates, paths, floorPaths, grantKeys, onPersonNeeded, remoteApproval, ownerCountersign, promptApproval, promptRefreeze, proxyAnswers, leaderAnswers and chatApproval",
            )
        })?;
        let names = gate_names();
        let mut gates = Self::default();
        for (key, value) in fields {
            match key.as_str() {
                "level" => gates.level = Some(level(value, "level")?),
                "max" => gates.max = Some(level(value, "max")?),
                "gates" => {
                    let object = value
                        .as_object()
                        .ok_or_else(|| fix("gates", "an object of gate names and values"))?;
                    for (name, value) in object {
                        if OBSOLETE_GATES.contains(&name.as_str()) {
                            gate_value(value, &format!("gates.{name}"))?;
                            gates.obsolete.push(format!("gates.{name}"));
                            continue;
                        }
                        if !names.contains(name) {
                            return Err(ConfigError {
                                message: format!(
                                    ".adlc/config.json or the policy file: unknown gate {KEY}.gates.{name}. Remove it; use only {}.",
                                    names.join(", ")
                                ),
                            });
                        }
                        let key = format!("gates.{name}");
                        let value = gate_value(value, &key)?;
                        if [POLICY_CHANGE, INSTRUCTION_APPROVAL].contains(&name.as_str())
                            && value != GateValue::Person
                        {
                            return Err(fix(&key, "person, the only value of this fixed gate,"));
                        }
                        gates.gates.push((name.clone(), value));
                    }
                }
                "paths" => {
                    let entries = value
                        .as_array()
                        .filter(|list| list.len() <= MAX_PATH_RULES)
                        .ok_or_else(|| {
                            fix("paths", "a list of at most 50 objects with paths and gate")
                        })?;
                    for entry in entries {
                        let object = entry
                            .as_object()
                            .filter(|o| {
                                o.len() == 2 && o.contains_key("paths") && o.contains_key("gate")
                            })
                            .ok_or_else(|| {
                                fix("paths", "a list of objects with only paths and gate")
                            })?;
                        gates.paths.push(PathGate {
                            paths: patterns(&object["paths"], "paths[].paths", true)?,
                            gate: gate_value(&object["gate"], "paths[].gate")?,
                        });
                    }
                }
                "floorPaths" => gates.floor_paths = patterns(value, "floorPaths", false)?,
                "onPersonNeeded" => {
                    gates.on_person_needed = Some(match value.as_str() {
                        Some("wait") => OnPersonNeeded::Wait,
                        Some("stop") => OnPersonNeeded::Stop,
                        _ => return Err(fix("onPersonNeeded", "wait or stop")),
                    })
                }
                "remoteApproval" => {
                    gates.remote_approval_required = Some(match value.as_str() {
                        Some("optional") => false,
                        Some("required") => true,
                        _ => return Err(fix("remoteApproval", "optional or required")),
                    })
                }
                "ownerCountersign" => {
                    gates.owner_countersign = Some(match value.as_str() {
                        Some("off") => false,
                        Some("required") => true,
                        _ => return Err(fix("ownerCountersign", "off or required")),
                    })
                }
                "promptApproval" => {
                    gates.prompt_approval = Some(match value.as_str() {
                        Some("off") => false,
                        Some("allowed") => true,
                        _ => return Err(fix("promptApproval", "off or allowed")),
                    })
                }
                "promptRefreeze" => {
                    if !matches!(value.as_str(), Some("off" | "allowed")) {
                        return Err(fix("promptRefreeze", "off or allowed"));
                    }
                    gates.obsolete.push("promptRefreeze".into());
                }
                "proxyAnswers" => {
                    gates.proxy_answers = Some(match value.as_str() {
                        Some("off") => false,
                        Some("allowed") => true,
                        _ => return Err(fix("proxyAnswers", "off or allowed")),
                    })
                }
                "leaderAnswers" => {
                    gates.leader_answers = Some(match value.as_str() {
                        Some("off") => false,
                        Some("allowed") => true,
                        _ => return Err(fix("leaderAnswers", "off or allowed")),
                    })
                }
                "chatApproval" => {
                    gates.chat_approval = Some(match value.as_str() {
                        Some("off") => false,
                        Some("allowed") => true,
                        _ => return Err(fix("chatApproval", "off or allowed")),
                    })
                }
                "grantKeys" => {
                    let invalid = || {
                        fix(
                            "grantKeys",
                            "a list of at most 20 distinct public keys, each one line of 1 to 1000 characters",
                        )
                    };
                    let keys = value
                        .as_array()
                        .filter(|list| list.len() <= MAX_GRANT_KEYS)
                        .ok_or_else(invalid)?;
                    for key in keys {
                        let key = key
                            .as_str()
                            .map(str::trim)
                            .filter(|key| {
                                (1..=1000).contains(&key.chars().count())
                                    && !key.chars().any(char::is_control)
                            })
                            .ok_or_else(invalid)?;
                        if gates.grant_keys.iter().any(|known| known == key) {
                            return Err(invalid());
                        }
                        gates.grant_keys.push(key.into());
                    }
                }
                other => {
                    return Err(ConfigError {
                        message: format!(
                            ".adlc/config.json or the policy file: unknown key {KEY}.{other}. Remove it; use only level, max, gates, paths, floorPaths, grantKeys, onPersonNeeded, remoteApproval, ownerCountersign, promptApproval, promptRefreeze, proxyAnswers, leaderAnswers and chatApproval."
                        ),
                    });
                }
            }
        }
        let max = gates.max.unwrap_or(Level::Autonomous);
        for (gate, value) in &gates.gates {
            if *value > cap(max, gate) {
                return Err(ConfigError {
                    message: format!(
                        ".adlc/config.json or the policy file: {KEY}.gates.{gate} is {}, above the {} that max {} allows. Lower the value to {} or person, or raise {KEY}.max.",
                        value.as_str(),
                        cap(max, gate).as_str(),
                        max.as_str(),
                        cap(max, gate).as_str()
                    ),
                });
            }
        }
        if let (Some(level), Some(max)) = (gates.level, gates.max)
            && level > max
        {
            return Err(ConfigError {
                message: format!(
                    ".adlc/config.json or the policy file: {KEY}.level {} is above {KEY}.max {}. Lower level or raise max.",
                    level.as_str(),
                    max.as_str()
                ),
            });
        }
        Ok(Some(gates))
    }

    fn gate(&self, name: &str) -> Option<GateValue> {
        self.gates
            .iter()
            .find(|(gate, _)| gate == name)
            .map(|(_, value)| *value)
    }
}

/// Who settles a gate of this value: `rules` for `policy`, `grant` for `grant` (the run
/// under a person's grant, else a person) and `person` for `person`.
pub fn decider(value: GateValue) -> &'static str {
    match value {
        GateValue::Policy => "rules",
        GateValue::Grant => "grant",
        GateValue::Person => "person",
    }
}

/// Who settles a human gate without a person in a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settles {
    /// The rules: the gate's value is `policy`.
    Rules,
    /// The run's grant: the gate's value is `grant` and the grant's scope names it.
    Grant,
}

/// Who approves a decision of the policy, rules first, then model: `rules` for a gate
/// that the rules settle alone, `model` for a gate that a person's grant opens (the model
/// approver must also approve it), and `person` for every other gate. The model approver
/// never decides a gate that the rules keep for a person.
pub fn approver(settles: Option<Settles>) -> &'static str {
    match settles {
        Some(Settles::Rules) => "rules",
        Some(Settles::Grant) => "model",
        None => "person",
    }
}

/// The floor gates of the decisions that come after the plan: waivers and review decisions
/// (contract §12). Each is `person` until the base config names it, and a
/// run settles it only under a person's grant: the rules, then the model approver.
pub const DECISION_GATES: &[&str] = &["waiver", "waiverNotBuilt", "reviewDecision"];

/// The gate of a waiver of a step that could run.
pub const WAIVER: &str = "waiver";
/// The gate of a waiver of a step that this version lacks.
pub const WAIVER_NOT_BUILT: &str = "waiverNotBuilt";
/// The gate of accepting or restarting a review.
pub const REVIEW_DECISION: &str = "reviewDecision";

/// The owner handovers of the review-like steps.
const REVIEW_HANDOVERS: &[&str] = &["handover-review", "handover-second-opinion"];

/// The gate of a waiver of `step`, whose latest `not-run` statement gives `reason`.
/// `waiverNotBuilt` only when this version does not build the step and the reason is the
/// core's own text for it. Every other waiver is `waiver`, so a reason alone never moves
/// a waiver to the other gate.
pub fn waiver_gate(step: &str, reason: &str) -> &'static str {
    if !crate::steps::BUILT.contains(&step) && reason == crate::steps::not_built(step) {
        WAIVER_NOT_BUILT
    } else {
        WAIVER
    }
}

/// Whether the policy decision `answer` to `question` is one that the floor gate `gate`
/// covers:
/// - `waiver` and `waiverNotBuilt`: `continue` to `not-run-<step>` for a waivable step;
/// - `reviewDecision`: `accept` at the owner handover of `review` or `second-opinion`.
pub fn decision_fits(gate: &str, question: &str, answer: &str) -> bool {
    match gate {
        WAIVER | WAIVER_NOT_BUILT => {
            answer == "continue"
                && question
                    .strip_prefix("not-run-")
                    .is_some_and(|step| adlc_evidence::WAIVABLE_STEPS.contains(&step))
        }
        REVIEW_DECISION => answer == "accept" && REVIEW_HANDOVERS.contains(&question),
        _ => false,
    }
}

/// The gate of the decisions after the plan in a run that changes a trust root. It is a
/// floor gate: `person` until the base config names it, and then open only under a
/// person's grant that names it (see [`Effective::keeps_decisions`]).
pub const TRUST_ROOT: &str = "trustRoot";

/// The plan-approval gates that a leader answer never settles, whatever the policy says: a
/// change to the gate policy, to an instruction document, to a trust root or to a CODEOWNERS
/// file (contract §12, "Leader answers"). Through these, a leader could approve a plan that
/// lifts its own guards.
pub const PERSON_ONLY_APPROVAL: &[&str] = &[
    POLICY_CHANGE,
    INSTRUCTION_APPROVAL,
    TRUST_ROOT_APPROVAL,
    OWNERSHIP_CHANGE,
];

/// Whether a leader answer may approve a plan whose plan-approval gates are `gates`.
pub fn leader_may_approve(gates: &[String]) -> bool {
    !gates
        .iter()
        .any(|gate| PERSON_ONLY_APPROVAL.contains(&gate.as_str()))
}

/// The signals that keep every decision after the plan with a person, whatever the
/// policy says: a change to the trust root or to the gate policy (a change under `.adlc/`
/// or a `floorPaths` entry). [`Effective::keeps_decisions`] lets the `trustRoot` gate
/// open a trust-root change; this function never does.
pub fn keeps_decisions(signals: &[crate::SignalId]) -> bool {
    signals.iter().any(|id| {
        matches!(
            id,
            crate::SignalId::TrustRootChange | crate::SignalId::GatePolicyChange
        )
    })
}

/// Whether the `floorPaths` entry `pattern` covers `path`: the glob matches it, or the
/// entry names a folder that holds it. The folder form fails closed for an entry
/// written without `/**`.
fn floor_path_covers(pattern: &str, path: &str) -> bool {
    adlc_paths::glob::matches(pattern, path)
        || path
            .strip_prefix(pattern.trim_end_matches('/'))
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The plan-approval gate of a signal that adds `plan-approval`. `gate-policy-change`
/// maps to the fixed gate `policyChange`, and `ownership-change` to `ownershipChange`.
pub fn approval_gate(signal: &str) -> String {
    if signal == "gate-policy-change" {
        POLICY_CHANGE.into()
    } else if signal == "ownership-change" {
        OWNERSHIP_CHANGE.into()
    } else {
        format!("planApproval.{signal}")
    }
}

/// The heading of the block that says why a person approves an ownership-only change.
pub const WHY_PERSON_HEADING: &str = "Why a person decides";

/// The "Why a person decides" block for a run with these signals. It names the signal,
/// the setting that changes the human gate and where to set it. `None` unless the run is
/// ownership-only: `ownership-change` without `trust-root-change`.
pub fn why_person(signals: &[crate::SignalId]) -> Option<String> {
    use crate::SignalId;
    if !signals.contains(&SignalId::OwnershipChange)
        || signals.contains(&SignalId::TrustRootChange)
        || signals.contains(&SignalId::InstructionChange)
    {
        return None;
    }
    Some(format!(
        "#### {WHY_PERSON_HEADING}\n\
         - Signal: `ownership-change`. The change edits CODEOWNERS files and no other trust-root path.\n\
         - Human gate: `{OWNERSHIP_CHANGE}` needs a person, so a person approves the plan. The second opinion does not run for this signal.\n\
         - To let a run settle it: in `.adlc/config.json`, set `{KEY}.gates.{OWNERSHIP_CHANGE}` to `grant` (a person's grant opens it) or `policy` (the rules settle it). Both need `{KEY}.max` `autonomous`, the default, in `.adlc/config.json` and in the organisation policy.\n\
         - To keep the second opinion: in `.adlc/config.json`, add the CODEOWNERS path to `signals.trust-root-change.paths`."
    ))
}

/// The plan-approval gates of a set of signals: one for each signal that adds
/// `plan-approval`, in signal order, without repeats. A plan with a `## Changed tests` or an
/// `## Outside states` section needs plan approval too, so each section adds its gate. A
/// spec-linked agreed decision adds the `planApproval.owner-decision` gate once.
pub fn approval_gates<'a>(
    signals: impl IntoIterator<Item = &'a crate::SignalId>,
    changed_tests: bool,
    outside_states: bool,
    linked_agreed: bool,
) -> Vec<String> {
    let mut gates = Vec::new();
    for id in signals {
        if crate::steps::added_by(*id).contains(&"plan-approval") {
            let gate = approval_gate(id.as_str());
            if !gates.contains(&gate) {
                gates.push(gate);
            }
        }
    }
    for (needed, gate) in [
        (changed_tests, CHANGED_TESTS_APPROVAL),
        (outside_states, OUTSIDE_STATES_APPROVAL),
        (linked_agreed, "planApproval.owner-decision"),
    ] {
        if needed && !gates.iter().any(|existing| existing == gate) {
            gates.push(gate.to_string());
        }
    }
    gates
}

/// Whether the GitHub author of the pull request may settle [`RETROACTIVE`] for a change to
/// `changed` (contract §12, "GitHub approval of a retroactive run"). `table` is the base's
/// effective table, `None` without a `humanGates` section. It is on by default. It is off
/// when a file names the gate `person`, when `max` keeps the gate at `person` (`strict` or
/// `standard`), or when a `paths` entry caps the gate at `person` for a changed path.
pub fn github_approval(table: Option<&Effective>, changed: &[String]) -> bool {
    let Some(table) = table else {
        return true;
    };
    let named_person = table.gates.iter().any(|row| {
        row.gate == RETROACTIVE && row.value == GateValue::Person && row.source != Origin::Default
    });
    let capped = table.paths.iter().any(|rule| {
        rule.gate == GateValue::Person
            && changed.iter().any(|path| {
                rule.paths
                    .iter()
                    .any(|pattern| adlc_paths::glob::matches(pattern, path))
            })
    });
    let kept = cap(table.max, RETROACTIVE) == GateValue::Person;
    !named_person && !kept && !capped
}

/// The schema of a gate record.
pub const RECORD_SCHEMA: &str = "adlc.gate-record/1";

/// The `gate-record` evidence of a closing statement (contract §9.2): who settled the
/// run's human gates, with each decision of the policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    pub counts: Counts,
    pub decisions: Vec<Decision>,
}

/// The number of decisions by each decider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub person: u64,
    /// Decisions of the rules without a grant.
    pub policy: u64,
    /// Decisions under the run's grant. Omitted when zero, so a record without a grant
    /// keeps its bytes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub grant: u64,
    /// Answers that a relayed proxy gave under `proxyAnswers`. Never a person's. Omitted
    /// when zero, so a record without one keeps its bytes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub proxy: u64,
    /// Answers that an opted-in leader chat gave under `leaderAnswers`. Never a person's.
    /// Omitted when zero, so a record without one keeps its bytes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub leader: u64,
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

/// One decision of the policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    pub gate: String,
    pub question: String,
    pub answer: String,
    pub approver: String,
    /// The id of the grant that opened the gate. Omitted for a `policy` gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    /// Why the decision was needed: the reason of a waived `not-run` statement, of a
    /// review handover, or of an older run's re-freeze request. Omitted when there is none, so a record
    /// without one keeps its bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Where a value in the effective table comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Default,
    Repository,
    Organisation,
    Fixed,
}

/// One row of the effective table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Row {
    pub gate: String,
    pub value: GateValue,
    /// Who settles the gate in this version: `rules` for `policy`, else `person`.
    pub decider: &'static str,
    pub source: Origin,
}

fn is_true(value: &bool) -> bool {
    *value
}

/// The effective policy of a repository and its organisation policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Effective {
    /// Whether the repository or the organisation policy holds a `humanGates` section.
    pub configured: bool,
    pub level: Level,
    pub level_source: Origin,
    pub max: Level,
    pub max_source: Origin,
    pub gates: Vec<Row>,
    pub paths: Vec<PathGate>,
    pub floor_paths: Vec<String>,
    pub grant_keys: usize,
    /// The grant keys of both files. The run and the gate check a grant's signature
    /// against them. Not shown: `grant_keys` gives their number.
    #[serde(skip)]
    pub grant_key_values: Vec<String>,
    /// What a run does when a human gate needs a person. The repository's value wins.
    pub on_person_needed: OnPersonNeeded,
    /// Whether every person plan approval must come from a remote decision. Either file
    /// can require it.
    #[serde(
        rename = "remoteApprovalRequired",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub remote_approval_required: bool,
    /// Whether the gate needs the owner's countersignature of the run's closing statement.
    /// Either file can require it, and neither can turn it off when the other requires it.
    /// It also requires remote approvals.
    #[serde(
        rename = "ownerCountersignRequired",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub owner_countersign_required: bool,
    /// Whether a person may approve a plan through the native question prompt. It needs
    /// `allowed` in one file and `off` in neither, so the organisation can forbid it.
    #[serde(
        rename = "promptApprovalAllowed",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub prompt_approval_allowed: bool,
    /// Keys of either file that change nothing any more, such as `promptRefreeze`, each
    /// with the file's origin.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub obsolete: Vec<String>,
    /// Whether a relayed proxy answer may settle a planner question. Like
    /// `prompt_approval_allowed`: `allowed` in one file and `off` in neither.
    #[serde(
        rename = "proxyAnswersAllowed",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub proxy_answers_allowed: bool,
    /// Whether an opted-in leader chat may answer the waits of a child run. Like
    /// `proxy_answers_allowed`: `allowed` in one file and `off` in neither.
    #[serde(
        rename = "leaderAnswersAllowed",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub leader_answers_allowed: bool,
    /// Whether the agent may relay the owner's chat approval of a plan under an adapter
    /// without its own chat approval. On unless a file sets `off`.
    #[serde(rename = "chatApprovalAllowed", skip_serializing_if = "is_true")]
    pub chat_approval_allowed: bool,
    /// The organisation policy file that the base's `.adlc/config.json` names, as
    /// written. A change to it keeps every decision after the plan with a person. Set by
    /// the reader of the base policy; `effective` leaves it empty.
    #[serde(skip)]
    pub policy_files: Vec<String>,
}

/// The effective table. The repository's values win over the organisation's. The lower
/// `max` of the two caps every value.
pub fn effective(repository: Option<&HumanGates>, organisation: Option<&HumanGates>) -> Effective {
    let pick = |get: &dyn Fn(&HumanGates) -> Option<Level>| {
        repository
            .and_then(get)
            .map(|level| (level, Origin::Repository))
            .or_else(|| {
                organisation
                    .and_then(get)
                    .map(|level| (level, Origin::Organisation))
            })
    };
    let (level, level_source) = pick(&|g| g.level).unwrap_or((Level::Strict, Origin::Default));
    let (max, max_source) = [
        repository.and_then(|g| g.max.map(|max| (max, Origin::Repository))),
        organisation.and_then(|g| g.max.map(|max| (max, Origin::Organisation))),
    ]
    .into_iter()
    .flatten()
    .min_by_key(|(max, _)| *max)
    .unwrap_or((Level::Autonomous, Origin::Default));
    let (level, level_source) = if level > max {
        (max, max_source)
    } else {
        (level, level_source)
    };
    let gates = gate_names()
        .into_iter()
        .map(|gate| {
            let (value, source) = if [POLICY_CHANGE, INSTRUCTION_APPROVAL].contains(&gate.as_str())
            {
                (GateValue::Person, Origin::Fixed)
            } else if let Some(value) = repository.and_then(|g| g.gate(&gate)) {
                (value, Origin::Repository)
            } else if let Some(value) = organisation.and_then(|g| g.gate(&gate)) {
                (value, Origin::Organisation)
            } else {
                let value = preset(level, &gate);
                let source = if value == GateValue::Person {
                    Origin::Default
                } else {
                    level_source
                };
                (value, source)
            };
            let (value, source) = if value > cap(max, &gate) {
                (cap(max, &gate), max_source)
            } else {
                (value, source)
            };
            // `policy` for an ownership-only change holds only when the repository names
            // it; any other source of that value falls back to `grant` (contract §12).
            let value = if gate == OWNERSHIP_CHANGE
                && value == GateValue::Policy
                && source != Origin::Repository
            {
                GateValue::Grant
            } else {
                value
            };
            Row {
                gate,
                value,
                decider: decider(value),
                source,
            }
        })
        .collect();
    let sections = repository.into_iter().chain(organisation);
    Effective {
        configured: repository.is_some() || organisation.is_some(),
        level,
        level_source,
        max,
        max_source,
        gates,
        paths: sections.clone().flat_map(|g| g.paths.clone()).collect(),
        floor_paths: sections
            .clone()
            .flat_map(|g| g.floor_paths.clone())
            .collect(),
        grant_keys: sections.clone().map(|g| g.grant_keys.len()).sum(),
        grant_key_values: sections.flat_map(|g| g.grant_keys.clone()).collect(),
        on_person_needed: repository
            .and_then(|g| g.on_person_needed)
            .or_else(|| organisation.and_then(|g| g.on_person_needed))
            .unwrap_or_default(),
        // The owner's countersignature counts only remote decisions as a person's
        // statements, so it requires remote approvals too.
        remote_approval_required: repository
            .into_iter()
            .chain(organisation)
            .any(|g| g.remote_approval_required == Some(true) || g.owner_countersign == Some(true)),
        owner_countersign_required: repository
            .into_iter()
            .chain(organisation)
            .any(|g| g.owner_countersign == Some(true)),
        prompt_approval_allowed: repository
            .into_iter()
            .chain(organisation)
            .any(|g| g.prompt_approval == Some(true))
            && !repository
                .into_iter()
                .chain(organisation)
                .any(|g| g.prompt_approval == Some(false)),
        obsolete: repository
            .into_iter()
            .flat_map(|g| {
                g.obsolete
                    .iter()
                    .map(|key| format!("{KEY}.{key} (repository)"))
            })
            .chain(organisation.into_iter().flat_map(|g| {
                g.obsolete
                    .iter()
                    .map(|key| format!("{KEY}.{key} (organisation)"))
            }))
            .collect(),
        proxy_answers_allowed: repository
            .into_iter()
            .chain(organisation)
            .any(|g| g.proxy_answers == Some(true))
            && !repository
                .into_iter()
                .chain(organisation)
                .any(|g| g.proxy_answers == Some(false)),
        leader_answers_allowed: repository
            .into_iter()
            .chain(organisation)
            .any(|g| g.leader_answers == Some(true))
            && !repository
                .into_iter()
                .chain(organisation)
                .any(|g| g.leader_answers == Some(false)),
        // Chat approval is on unless a file turns it off.
        chat_approval_allowed: !repository
            .into_iter()
            .chain(organisation)
            .any(|g| g.chat_approval == Some(false)),
        policy_files: Vec::new(),
    }
}

impl Effective {
    /// The value of `gate` for a change to `changed`: the table value, capped by the
    /// gate of every `paths` entry that a changed path matches. An unknown gate is `person`.
    pub fn value(&self, gate: &str, changed: &[String]) -> GateValue {
        self.value_under(gate, changed, None)
    }

    /// Like [`Self::value`], where a standing grant's personal `level` raises a gate whose
    /// preset at that level is above its table value. It raises the gate to `grant` at
    /// most, and never above the cap of the table's `max`: a person's grant still settles
    /// it. `policyChange` never moves.
    pub fn value_under(&self, gate: &str, changed: &[String], level: Option<Level>) -> GateValue {
        let mut value = self
            .gates
            .iter()
            .find(|row| row.gate == gate)
            .map_or(GateValue::Person, |row| row.value);
        if let Some(level) = level
            && ![POLICY_CHANGE, INSTRUCTION_APPROVAL].contains(&gate)
            && preset(level, gate) > value
        {
            value = value.max(GateValue::Grant.min(cap(self.max, gate)));
        }
        for rule in &self.paths {
            if changed.iter().any(|path| {
                rule.paths
                    .iter()
                    .any(|pattern| adlc_paths::glob::matches(pattern, path))
            }) {
                value = value.min(rule.gate);
            }
        }
        value
    }

    /// The first changed path whose `paths` entry caps `gate` below its table value, with
    /// that cap. `None` when no entry lowers the gate.
    pub fn path_cap<'a>(&self, gate: &str, changed: &'a [String]) -> Option<(&'a str, GateValue)> {
        self.path_cap_under(gate, changed, None)
    }

    /// Like [`Self::path_cap`], where the gate's value is first raised by a standing
    /// grant's personal `level`, as in [`Self::value_under`]. So a cap below the raised
    /// value counts, even when it is not below the table value.
    pub fn path_cap_under<'a>(
        &self,
        gate: &str,
        changed: &'a [String],
        level: Option<Level>,
    ) -> Option<(&'a str, GateValue)> {
        let value = self.value_under(gate, &[], level);
        changed.iter().find_map(|path| {
            self.paths
                .iter()
                .filter(|rule| rule.gate < value)
                .find(|rule| {
                    rule.paths
                        .iter()
                        .any(|pattern| adlc_paths::glob::matches(pattern, path))
                })
                .map(|rule| (path.as_str(), rule.gate))
        })
    }

    /// Whether the rules settle `gate` for a change to `changed`, without a grant.
    pub fn by_policy(&self, gate: &str, changed: &[String]) -> bool {
        ![POLICY_CHANGE, INSTRUCTION_APPROVAL].contains(&gate)
            && self.value(gate, changed) == GateValue::Policy
    }

    /// Who settles `gate` for a change to `changed` without a person. `grant` is the run's
    /// valid grant, if any: its scope and its personal level. `None`: a person settles it.
    pub fn settles(
        &self,
        gate: &str,
        changed: &[String],
        grant: Option<&crate::grants::Grant>,
    ) -> Option<Settles> {
        if [POLICY_CHANGE, INSTRUCTION_APPROVAL].contains(&gate) {
            return None;
        }
        let level = grant.and_then(|grant| grant.personal_level);
        match self.value_under(gate, changed, level) {
            GateValue::Policy => Some(Settles::Rules),
            GateValue::Grant if grant.is_some_and(|grant| grant.covers(gate)) => {
                Some(Settles::Grant)
            }
            _ => None,
        }
    }

    /// Whether a run with these signals that changes `changed` and holds `grant` keeps
    /// every decision after the plan with a person. These always do; that floor is fixed:
    /// - the signal `gate-policy-change`, which covers the policy file and the grant keys;
    /// - a changed path under `.adlc/` outside `.adlc/changes/`, under a `floorPaths`
    ///   entry of either file, or the policy file ([`Self::policy_files`]). These hold
    ///   even when the signals miss them, for example when only the organisation policy
    ///   holds a `humanGates` section;
    /// - the signal `ownership-change`, or a changed CODEOWNERS file.
    ///
    /// The signal `trust-root-change` also does, unless the `trustRoot` gate is open: its
    /// value is `grant` and the valid grant names it. `trustRoot` never reaches `policy`,
    /// so the rules alone never open it.
    pub fn keeps_decisions(
        &self,
        signals: &[crate::SignalId],
        changed: &[String],
        grant: Option<&crate::grants::Grant>,
    ) -> bool {
        signals.iter().any(|id| {
            matches!(
                id,
                crate::SignalId::GatePolicyChange | crate::SignalId::OwnershipChange
            )
        }) || changed.iter().any(|path| {
            crate::in_fixed_floor(path)
                || crate::is_codeowners(path)
                || self
                    .policy_files
                    .iter()
                    .any(|policy| policy.eq_ignore_ascii_case(path))
                || self
                    .floor_paths
                    .iter()
                    .any(|pattern| floor_path_covers(pattern, path))
        }) || (signals.contains(&crate::SignalId::TrustRootChange)
            && self.settles(TRUST_ROOT, changed, grant) != Some(Settles::Grant))
    }

    /// Who settles a decision after the plan without a person: the policy `answer` to
    /// `question` on the floor gate `gate` ([`DECISION_GATES`]). Only the run's grant can
    /// open it, and then the model approver must also approve it. `None`: a person
    /// decides. That holds for an answer that the gate does not cover, for a run that
    /// changes the gate policy, and for a run that changes the trust root unless the
    /// grant also opens `trustRoot` ([`Self::keeps_decisions`]).
    #[allow(clippy::too_many_arguments)]
    pub fn settles_decision(
        &self,
        gate: &str,
        question: &str,
        answer: &str,
        changed: &[String],
        signals: &[crate::SignalId],
        grant: Option<&crate::grants::Grant>,
    ) -> Option<Settles> {
        if !DECISION_GATES.contains(&gate)
            || !decision_fits(gate, question, answer)
            || self.keeps_decisions(signals, changed, grant)
        {
            return None;
        }
        // A floor gate never reaches `policy`; only a person's grant opens it.
        self.settles(gate, changed, grant)
            .filter(|settles| *settles == Settles::Grant)
    }

    /// Whether the rules may approve a plan with these plan-approval gates: at least one
    /// gate, and the rules settle each one.
    pub fn allows_approval(&self, gates: &[String], changed: &[String]) -> bool {
        self.allows_approval_with(gates, changed, None)
    }

    /// Like [`Self::allows_approval`], where a valid grant opens its `grant` gates.
    pub fn allows_approval_with(
        &self,
        gates: &[String],
        changed: &[String],
        grant: Option<&crate::grants::Grant>,
    ) -> bool {
        !gates.is_empty()
            && gates
                .iter()
                .all(|gate| self.settles(gate, changed, grant).is_some())
    }

    /// The lines that `doctor` prints for the table.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "human-gates: level {} ({}), max {} ({}); the rules settle policy gates and a person settles the others",
            self.level.as_str(),
            origin(self.level_source),
            self.max.as_str(),
            origin(self.max_source)
        )];
        lines.extend(self.gates.iter().map(|row| {
            format!(
                "human-gate {}: {}; decider {}; source {}",
                row.gate,
                row.value.as_str(),
                row.decider,
                origin(row.source)
            )
        }));
        for rule in &self.paths {
            lines.push(format!(
                "human-gates paths {}: {}",
                rule.paths.join(", "),
                rule.gate.as_str()
            ));
        }
        if !self.floor_paths.is_empty() {
            lines.push(format!(
                "human-gates floorPaths: {}",
                self.floor_paths.join(", ")
            ));
        }
        if self.grant_keys > 0 {
            lines.push(format!("human-gates grantKeys: {}", self.grant_keys));
        }
        if self.remote_approval_required {
            lines.push("human-gates remoteApproval: required".into());
        }
        if self.owner_countersign_required {
            lines.push("human-gates ownerCountersign: required".into());
        }
        if self.prompt_approval_allowed {
            lines.push("human-gates promptApproval: allowed".into());
        }
        for key in &self.obsolete {
            lines.push(format!(
                "human-gates obsolete: {key} changes nothing; remove it"
            ));
        }
        if self.proxy_answers_allowed {
            lines.push("human-gates proxyAnswers: allowed".into());
        }
        if self.leader_answers_allowed {
            lines.push("human-gates leaderAnswers: allowed".into());
        }
        if !self.chat_approval_allowed {
            lines.push("human-gates chatApproval: off".into());
        }
        lines
    }
}

fn origin(origin: Origin) -> &'static str {
    match origin {
        Origin::Default => "default",
        Origin::Repository => "repository",
        Origin::Organisation => "organisation",
        Origin::Fixed => "fixed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(section: Value) -> Result<Option<HumanGates>, ConfigError> {
        HumanGates::from_config(&json!({ KEY: section }))
    }

    #[test]
    fn chat_approval_holds_unless_a_file_turns_it_off() {
        let allowed = parse(json!({"chatApproval": "allowed"})).unwrap().unwrap();
        let off = parse(json!({"chatApproval": "off"})).unwrap().unwrap();
        let unset = parse(json!({"level": "strict"})).unwrap().unwrap();
        // (repository, organisation) and whether a relayed chat approval holds.
        for (repository, organisation, holds) in [
            (None, None, true),
            (Some(&unset), None, true),
            (Some(&off), None, false),
            (None, Some(&off), false),
            (Some(&allowed), None, true),
            (None, Some(&allowed), true),
            (Some(&allowed), Some(&unset), true),
            (Some(&allowed), Some(&off), false),
            (Some(&off), Some(&allowed), false),
        ] {
            let table = effective(repository, organisation);
            assert_eq!(table.chat_approval_allowed, holds, "{table:?}");
            // It changes no gate value and turns on no other opt-in.
            assert!(!table.prompt_approval_allowed && !table.proxy_answers_allowed);
            let values = |t: &Effective| -> Vec<(String, GateValue)> {
                t.gates
                    .iter()
                    .map(|row| (row.gate.clone(), row.value))
                    .collect()
            };
            assert_eq!(values(&table), values(&effective(None, None)));
        }
        for value in [json!("yes"), json!(true), json!(null)] {
            assert!(parse(json!({"chatApproval": value})).is_err(), "{value}");
        }
    }

    #[test]
    fn every_signal_that_adds_plan_approval_has_a_gate() {
        let names = gate_names();
        for id in crate::SignalId::ALL {
            let gate = format!("planApproval.{}", id.as_str());
            let adds = crate::steps::added_by(id).contains(&"plan-approval");
            let renamed = [
                crate::SignalId::GatePolicyChange,
                crate::SignalId::OwnershipChange,
            ];
            // The gate of a signal that no longer adds plan approval stays, so older settings
            // that name it still parse. No step asks it.
            let kept = [crate::SignalId::ExistingTestChange];
            let expected = (adds && !renamed.contains(&id)) || kept.contains(&id);
            assert_eq!(names.contains(&gate), expected, "{gate}");
            if adds {
                assert!(names.contains(&approval_gate(id.as_str())), "{gate}");
            }
        }
    }

    #[test]
    fn why_person_names_the_signal_the_setting_and_where_to_set_it() {
        use crate::SignalId::{GatePolicyChange, OwnershipChange, TrustRootChange};
        let text = why_person(&[OwnershipChange]).unwrap();
        assert!(text.starts_with("#### Why a person decides\n"), "{text}");
        for part in [
            "`ownership-change`",
            "`ownershipChange` needs a person",
            "The second opinion does not run",
            "set `humanGates.gates.ownershipChange` to `grant`",
            "or `policy` (the rules settle it)",
            "`humanGates.max` `autonomous`",
            "in the organisation policy",
            "`signals.trust-root-change.paths`",
            "in `.adlc/config.json`",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert_eq!(text.lines().count(), 5, "{text}");
        assert_eq!(why_person(&[OwnershipChange, GatePolicyChange]), Some(text));
        assert_eq!(why_person(&[OwnershipChange, TrustRootChange]), None);
        assert_eq!(why_person(&[TrustRootChange]), None);
        assert_eq!(why_person(&[]), None);
    }

    #[test]
    fn ownership_change_is_an_adjustable_floor_gate() {
        assert_eq!(approval_gate("ownership-change"), OWNERSHIP_CHANGE);
        for level in Level::ALL {
            assert_eq!(preset(level, OWNERSHIP_CHANGE), GateValue::Person);
        }
        assert_eq!(cap(Level::Autonomous, OWNERSHIP_CHANGE), GateValue::Policy);
        assert_eq!(cap(Level::Standard, OWNERSHIP_CHANGE), GateValue::Person);
        assert_eq!(
            cap(Level::Autonomous, TRUST_ROOT_APPROVAL),
            GateValue::Grant
        );
        assert!(parse(json!({"gates": {"ownershipChange": "grant"}})).is_ok());
        assert!(parse(json!({"gates": {"ownershipChange": "policy"}})).is_ok());
        assert!(parse(json!({"max": "standard", "gates": {"ownershipChange": "grant"}})).is_err());
        let policy = parse(json!({"gates": {"ownershipChange": "policy"}}))
            .unwrap()
            .unwrap();
        let value = |repository: Option<&HumanGates>, organisation: Option<&HumanGates>| {
            effective(repository, organisation).value(OWNERSHIP_CHANGE, &[])
        };
        assert_eq!(value(Some(&policy), None), GateValue::Policy);
        // Only the repository's own section sets `policy`; from the organisation, it is `grant`.
        assert_eq!(value(None, Some(&policy)), GateValue::Grant);
        // A lower organisation max caps it.
        let standard = parse(json!({"max": "standard"})).unwrap().unwrap();
        assert_eq!(value(Some(&policy), Some(&standard)), GateValue::Person);
    }

    #[test]
    fn every_key_parses() {
        let gates = parse(json!({
            "level": "standard",
            "max": "autonomous",
            "gates": {"trustRoot": "grant", "planApproval.unclear-request": "policy"},
            "paths": [{"paths": ["payments/**"], "gate": "person"}],
            "floorPaths": [".github/workflows/gate.yml"],
            "grantKeys": ["key-one", "key-two"]
        }))
        .unwrap()
        .unwrap();
        assert_eq!(gates.level, Some(Level::Standard));
        assert_eq!(gates.max, Some(Level::Autonomous));
        assert_eq!(gates.gates.len(), 2);
        assert_eq!(gates.paths[0].gate, GateValue::Person);
        assert_eq!(gates.floor_paths, [".github/workflows/gate.yml"]);
        assert_eq!(gates.grant_keys.len(), 2);
    }

    #[test]
    fn unknown_keys_and_bad_values_name_the_fix() {
        for (section, words) in [
            (json!({"lvl": "strict"}), "unknown key humanGates.lvl"),
            (json!({"level": "loose"}), "strict, standard or autonomous"),
            (
                json!({"gates": {"merge": "person"}}),
                "unknown gate humanGates.gates.merge",
            ),
            (
                json!({"gates": {"questions": "bot"}}),
                "person, grant or policy",
            ),
            (json!({"gates": {"policyChange": "policy"}}), "fixed gate"),
            (
                json!({"gates": {"planApproval.gate-policy-change": "person"}}),
                "unknown gate",
            ),
            (
                json!({"paths": [{"paths": ["a/**"]}]}),
                "only paths and gate",
            ),
            (
                json!({"paths": [{"paths": [], "gate": "person"}]}),
                "path globs",
            ),
            (json!({"floorPaths": ["/abs"]}), "humanGates.floorPaths"),
            (json!({"grantKeys": ["k", "k"]}), "distinct public keys"),
            (
                json!({"level": "autonomous", "max": "standard"}),
                "Lower level or raise max",
            ),
            (json!("strict"), "an object"),
        ] {
            let error = parse(section.clone()).unwrap_err().message;
            assert!(error.contains(words), "{section}: {error}");
            assert!(
                error.contains("remove it")
                    || error.contains("Remove it")
                    || error.contains("Lower")
                    || error.contains("Write it"),
                "{error}"
            );
        }
    }

    #[test]
    fn without_a_section_every_gate_needs_a_person() {
        let table = effective(None, None);
        assert!(!table.configured);
        assert_eq!(table.level, Level::Strict);
        assert!(table.gates.iter().all(|row| row.value == GateValue::Person));
        assert!(table.gates.iter().all(|row| row.decider == "person"));
        assert_eq!(table.gates.last().unwrap().gate, POLICY_CHANGE);
        assert_eq!(table.gates.last().unwrap().source, Origin::Fixed);
    }

    #[test]
    fn presets_keep_the_floor_and_max_caps() {
        let repository = parse(json!({"level": "autonomous", "gates": {"waiver": "grant"}}))
            .unwrap()
            .unwrap();
        let organisation = parse(json!({"max": "standard", "gates": {"handover": "person"}}))
            .unwrap()
            .unwrap();
        let table = effective(Some(&repository), Some(&organisation));
        let row = |name: &str| table.gates.iter().find(|row| row.gate == name).unwrap();
        assert_eq!(table.level, Level::Standard);
        assert_eq!(table.level_source, Origin::Organisation);
        assert_eq!(row("questions").value, GateValue::Policy);
        assert_eq!(row("questions").source, Origin::Organisation);
        assert_eq!(row("handover").value, GateValue::Person);
        assert_eq!(row("handover").source, Origin::Organisation);
        assert_eq!(row("planApproval.sensitive-code").value, GateValue::Person);
        assert_eq!(row("trustRoot").value, GateValue::Person);
        assert_eq!(row("trustRoot").source, Origin::Default);
        // The organisation's lower max caps the repository's named value.
        assert_eq!(row("waiver").value, GateValue::Person);
        assert_eq!(row("waiver").source, Origin::Organisation);
        assert_eq!(row(POLICY_CHANGE).value, GateValue::Person);
        assert_eq!(
            row("planApproval.trust-root-change").value,
            GateValue::Person
        );
    }

    #[test]
    fn standard_lets_the_rules_settle_the_low_risk_gates() {
        let repository = parse(json!({"level": "standard"})).unwrap().unwrap();
        let table = effective(Some(&repository), None);
        let deciders: Vec<_> = table
            .gates
            .iter()
            .filter(|row| row.decider == "rules")
            .map(|row| row.gate.as_str())
            .collect();
        assert_eq!(deciders, LOW_RISK);
        assert!(table.by_policy("planApproval.unclear-request", &[]));
        assert!(!table.by_policy("planApproval.sensitive-code", &[]));
        assert!(!table.by_policy(POLICY_CHANGE, &[]));
        assert!(!table.by_policy("unknown", &[]));
    }

    #[test]
    fn grant_gates_need_a_person_without_a_grant_that_names_them() {
        let repository = parse(json!({"level": "autonomous"})).unwrap().unwrap();
        let table = effective(Some(&repository), None);
        let row = |name: &str| table.gates.iter().find(|row| row.gate == name).unwrap();
        assert_eq!(row("waiverNotBuilt").value, GateValue::Grant);
        assert_eq!(row("waiverNotBuilt").decider, "grant");
        assert!(!table.by_policy("waiverNotBuilt", &[]));
        assert_eq!(table.settles("waiverNotBuilt", &[], None), None);
        let other = grant(&["planApproval.sensitive-code"], None);
        assert_eq!(table.settles("waiverNotBuilt", &[], Some(&other)), None);
        let named = grant(&["waiverNotBuilt"], None);
        assert_eq!(
            table.settles("waiverNotBuilt", &[], Some(&named)),
            Some(Settles::Grant)
        );
        // A grant never opens policyChange or a gate that the table keeps at person.
        let names = gate_names();
        let all: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|g| ![POLICY_CHANGE, INSTRUCTION_APPROVAL].contains(g))
            .collect();
        let all = grant(&all, None);
        assert_eq!(table.settles(POLICY_CHANGE, &[], Some(&all)), None);
        assert_eq!(table.settles(INSTRUCTION_APPROVAL, &[], Some(&all)), None);
        assert_eq!(
            table.value_under(INSTRUCTION_APPROVAL, &[], Some(Level::Autonomous)),
            GateValue::Person
        );
        assert_eq!(table.settles("trustRoot", &[], Some(&all)), None);
        assert_eq!(table.settles("questions", &[], None), Some(Settles::Rules));
    }

    #[test]
    fn only_a_grant_that_opens_trust_root_lets_a_trust_root_change_reach_a_decision() {
        use crate::SignalId::{GatePolicyChange, SensitiveCode, TrustRootChange};
        let decisions = json!({"waiver": "grant", "reviewDecision": "grant"});
        let mut named = decisions.clone();
        named["trustRoot"] = json!("grant");
        let opened = effective(
            Some(
                &parse(json!({"level": "autonomous", "gates": named}))
                    .unwrap()
                    .unwrap(),
            ),
            None,
        );
        let unnamed = effective(
            Some(
                &parse(json!({"level": "autonomous", "gates": decisions}))
                    .unwrap()
                    .unwrap(),
            ),
            None,
        );
        let with = grant(&["waiver", "trustRoot"], None);
        let without = grant(&["waiver"], None);
        let waive = |table: &Effective, signals: &[crate::SignalId], grant| {
            table.settles_decision(WAIVER, "not-run-mutation", "continue", &[], signals, grant)
        };
        let trust = [SensitiveCode, TrustRootChange];
        assert_eq!(waive(&opened, &trust, Some(&with)), Some(Settles::Grant));
        assert!(!opened.keeps_decisions(&trust, &[], Some(&with)));
        // The grant does not name trustRoot, the base does not name it, or no grant.
        assert_eq!(waive(&opened, &trust, Some(&without)), None);
        assert_eq!(waive(&unnamed, &trust, Some(&with)), None);
        assert_eq!(waive(&opened, &trust, None), None);
        // A change to the gate policy stays with a person.
        let policy = [TrustRootChange, GatePolicyChange];
        assert!(opened.keeps_decisions(&policy, &[], Some(&with)));
        assert_eq!(waive(&opened, &policy, Some(&with)), None);
        // A paths cap on trustRoot keeps a person for a change under it.
        let capped = effective(
            Some(
                &parse(json!({
                    "level": "autonomous",
                    "gates": {"waiver": "grant", "trustRoot": "grant"},
                    "paths": [{"paths": [".github/**"], "gate": "person"}]
                }))
                .unwrap()
                .unwrap(),
            ),
            None,
        );
        let changed = [".github/workflows/ci.yml".to_string()];
        assert!(capped.keeps_decisions(&trust, &changed, Some(&with)));
        assert!(!capped.keeps_decisions(&trust, &[], Some(&with)));
        // The fixed floor holds even when the signals miss it: `.adlc/` outside the run
        // folders, a CODEOWNERS file, `ownership-change`, a floorPaths entry and the
        // policy file.
        let mut floored = opened.clone();
        floored.floor_paths = vec![".github/workflows/gate.yml".into()];
        floored.policy_files = vec!["policy/org.json".into()];
        for path in [
            ".adlc/config.json",
            ".ADLC/config.json",
            ".adlc./config.json",
            ".adlc /config.json",
            ".github/workflows/gate.yml/x",
            "CODEOWNERS",
            "docs/codeowners",
            ".github/workflows/gate.yml",
            "policy/org.json",
        ] {
            let changed = [path.to_string()];
            assert!(
                floored.keeps_decisions(&trust, &changed, Some(&with)),
                "{path}"
            );
        }
        assert!(floored.keeps_decisions(
            &[TrustRootChange, crate::SignalId::OwnershipChange],
            &[],
            Some(&with)
        ));
        let own = [".adlc/changes/run-1/spec.md".to_string()];
        assert!(!floored.keeps_decisions(&trust, &own, Some(&with)));
        // The free function never opens a trust-root change.
        assert!(keeps_decisions(&trust));
        // Without a trust-root or policy signal, trustRoot plays no part.
        assert!(!unnamed.keeps_decisions(&[SensitiveCode], &[], None));
    }

    fn grant(scope: &[&str], level: Option<Level>) -> crate::grants::Grant {
        crate::grants::Grant {
            repository: "acme/app".into(),
            scope: scope.iter().map(|gate| gate.to_string()).collect(),
            expires: "2999-01-01T00:00:00Z".into(),
            issued: None,
            request: None,
            personal_level: level,
        }
    }

    #[test]
    fn a_personal_level_raises_gates_to_grant_only_under_a_grant_and_the_cap() {
        let strict = parse(json!({"level": "strict"})).unwrap().unwrap();
        let table = effective(Some(&strict), None);
        let scope = ["questions", "planApproval.sensitive-code", "trustRoot"];
        // Without a personal level, a strict table needs a person.
        let plain = grant(&scope, None);
        assert_eq!(table.settles("questions", &[], Some(&plain)), None);
        // A standing grant with a personal level raises the gate to grant, never policy.
        let raised = grant(&scope, Some(Level::Autonomous));
        assert_eq!(
            table.value_under("questions", &[], Some(Level::Autonomous)),
            GateValue::Grant
        );
        assert_eq!(
            table.settles("questions", &[], Some(&raised)),
            Some(Settles::Grant)
        );
        assert_eq!(
            table.settles("planApproval.sensitive-code", &[], Some(&raised)),
            Some(Settles::Grant)
        );
        // The floor keeps its preset of person at every level.
        assert_eq!(table.settles("trustRoot", &[], Some(&raised)), None);
        // A gate outside the scope needs a person.
        assert_eq!(table.settles("handover", &[], Some(&raised)), None);
        // The table's max caps the raise.
        let capped = parse(json!({"level": "strict", "max": "standard"}))
            .unwrap()
            .unwrap();
        let table = effective(Some(&capped), None);
        assert_eq!(
            table.settles("planApproval.sensitive-code", &[], Some(&raised)),
            None
        );
        assert_eq!(
            table.settles("questions", &[], Some(&raised)),
            Some(Settles::Grant)
        );
        // A paths entry still caps the raised value.
        let paths = parse(json!({"paths": [{"paths": ["payments/**"], "gate": "person"}]}))
            .unwrap()
            .unwrap();
        let table = effective(Some(&paths), None);
        assert_eq!(
            table.settles("questions", &["payments/a.rs".into()], Some(&raised)),
            None
        );
        // An organisation max caps it too.
        let org = parse(json!({"max": "strict"})).unwrap().unwrap();
        let table = effective(Some(&strict), Some(&org));
        assert_eq!(table.settles("questions", &[], Some(&raised)), None);
    }

    #[test]
    fn a_paths_entry_caps_a_change_under_it() {
        let repository = parse(json!({
            "level": "standard",
            "paths": [{"paths": ["payments/**"], "gate": "person"}]
        }))
        .unwrap()
        .unwrap();
        let table = effective(Some(&repository), None);
        assert!(table.by_policy("questions", &["src/lib.rs".into()]));
        assert!(!table.by_policy(
            "questions",
            &["src/lib.rs".into(), "payments/card.rs".into()]
        ));
        assert_eq!(
            table.value("questions", &["payments/card.rs".into()]),
            GateValue::Person
        );
        let changed = ["src/lib.rs".to_string(), "payments/card.rs".to_string()];
        assert_eq!(
            table.path_cap("questions", &changed),
            Some(("payments/card.rs", GateValue::Person))
        );
        assert_eq!(table.path_cap("questions", &changed[..1]), None);
        assert_eq!(table.path_cap("trustRoot", &changed), None);
    }

    #[test]
    fn a_paths_entry_caps_a_gate_that_a_personal_level_raised() {
        let repository = parse(json!({
            "level": "standard",
            "max": "autonomous",
            "paths": [{"paths": ["deploy/**"], "gate": "person"}]
        }))
        .unwrap()
        .unwrap();
        let table = effective(Some(&repository), None);
        let changed = ["deploy/app.yml".to_string()];
        let gate = "planApproval.sensitive-code";
        // The table value is already person: no entry is below it.
        assert_eq!(table.path_cap(gate, &changed), None);
        // A personal level of autonomous raises the gate to grant, and the entry caps it.
        assert_eq!(
            table.path_cap_under(gate, &changed, Some(Level::Autonomous)),
            Some(("deploy/app.yml", GateValue::Person))
        );
        assert_eq!(
            table.path_cap_under(gate, &["src/lib.rs".into()], Some(Level::Autonomous)),
            None
        );
        let raised = grant(&[gate], Some(Level::Autonomous));
        assert_eq!(
            table.settles(gate, &[], Some(&raised)),
            Some(Settles::Grant)
        );
        assert_eq!(table.settles(gate, &changed, Some(&raised)), None);
    }

    #[test]
    fn approval_gates_follow_the_signals_that_add_plan_approval() {
        use crate::SignalId;
        assert_eq!(
            approval_gates(
                &[SignalId::UnclearRequest, SignalId::BehaviorChange],
                false,
                false,
                false
            ),
            ["planApproval.unclear-request"]
        );
        assert_eq!(
            approval_gates(
                &[SignalId::UnclearRequest, SignalId::GatePolicyChange],
                false,
                false,
                false
            ),
            ["planApproval.unclear-request", POLICY_CHANGE]
        );
        for (signals, changed_tests, outside_states, agreed_decision, expected) in [
            (
                vec![SignalId::OwnerDecision, SignalId::BehaviorChange],
                false,
                false,
                false,
                vec!["planApproval.owner-decision"],
            ),
            (
                vec![SignalId::BehaviorChange],
                true,
                false,
                false,
                vec![CHANGED_TESTS_APPROVAL],
            ),
            (
                vec![SignalId::BehaviorChange],
                false,
                true,
                false,
                vec![OUTSIDE_STATES_APPROVAL],
            ),
            (
                vec![SignalId::OwnerDecision],
                true,
                true,
                false,
                vec![
                    "planApproval.owner-decision",
                    CHANGED_TESTS_APPROVAL,
                    OUTSIDE_STATES_APPROVAL,
                ],
            ),
            (
                vec![],
                false,
                false,
                true,
                vec!["planApproval.owner-decision"],
            ),
            (
                vec![SignalId::BehaviorChange],
                false,
                false,
                true,
                vec!["planApproval.owner-decision"],
            ),
            (
                vec![SignalId::OwnerDecision],
                false,
                false,
                true,
                vec!["planApproval.owner-decision"],
            ),
            (
                vec![SignalId::OwnerDecision],
                true,
                true,
                true,
                vec![
                    "planApproval.owner-decision",
                    CHANGED_TESTS_APPROVAL,
                    OUTSIDE_STATES_APPROVAL,
                ],
            ),
        ] {
            assert_eq!(
                approval_gates(&signals, changed_tests, outside_states, agreed_decision),
                expected
            );
        }
        let table = effective(
            Some(&parse(json!({"level": "autonomous"})).unwrap().unwrap()),
            None,
        );
        assert!(table.allows_approval(&["planApproval.unclear-request".into()], &[]));
        assert!(!table.allows_approval(&[], &[]));
        assert!(!table.allows_approval(
            &["planApproval.unclear-request".into(), POLICY_CHANGE.into()],
            &[]
        ));
        assert!(!table.allows_approval(&["planApproval.sensitive-code".into()], &[]));
    }

    #[test]
    fn a_named_value_above_max_refuses() {
        for (section, words) in [
            (
                json!({"gates": {"trustRoot": "policy"}}),
                "above the grant that max autonomous allows",
            ),
            (
                json!({"max": "standard", "gates": {"waiverNotBuilt": "grant"}}),
                "above the person that max standard allows",
            ),
            (
                json!({"max": "strict", "gates": {"questions": "policy"}}),
                "above the person that max strict allows",
            ),
        ] {
            let error = parse(section.clone()).unwrap_err().message;
            assert!(error.contains(words), "{section}: {error}");
            assert!(error.contains("raise humanGates.max"), "{error}");
        }
        assert!(parse(json!({"max": "standard", "gates": {"questions": "policy"}})).is_ok());
    }
}
