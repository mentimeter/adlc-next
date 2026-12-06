//! The human gate policy in a run (contract §12, "Repository `humanGates`").
//!
//! The policy is the second caller of the shared settlement loop. Its answers are
//! `by: policy`. It answers planner questions with their recommendation, retries a
//! handover once and approves a plan, only where the run base's effective table lets
//! the rules settle that gate, or the run's grant opens it (contract §12, "Run grants").
//! Rules, then model: a decision that the grant opens also needs the model approver's
//! `approve` ([`crate::approver`]). Under a person's grant, the floor gates that the base
//! config names also let the policy waive a step, accept a review at its rounds limit and
//! confirm a re-freeze at build. Every other question stays with a person.
use crate::{
    engine::Engine,
    git::Repo,
    refusal::Refusal,
    settle::{Choice, Failure, Settler},
    state::{self, AnswerBy, Question, RunState, RunStatus},
};
use adlc_signals::gates::{Effective, GateValue, Settles};
use serde_json::{Value, json};

/// The gate of planner questions.
pub(crate) const QUESTIONS: &str = "questions";
/// The gate of a handover to a person.
pub(crate) const HANDOVER: &str = "handover";
/// The approver of a decision that the rules settle alone.
pub(crate) const APPROVER: &str = "rules";

/// The effective table of the run base, with the paths that the run changed, the paths
/// that its plan names and the run's grant while it holds.
pub(crate) struct Policy {
    table: Effective,
    changed: Vec<String>,
    /// The plan's change list: the ticket's `scope` entries, paths or globs. Empty when
    /// the plan has none yet. Before the run changes a file, only the plan says where the
    /// change goes, so the `paths` caps and the floor paths also match these.
    planned: Vec<String>,
    /// The signals that the base's rules raise on the run's diff, as the gate computes
    /// them. They do not depend on the run folder.
    diff_signals: Vec<adlc_signals::SignalId>,
    grant: Option<crate::grant::Held>,
}

impl Policy {
    /// Reads the policy of the run's base commit: its `.adlc/config.json` and the policy
    /// file that it names, as the gate reads them. Never the working tree. `None` without
    /// a `humanGates` section, or when the base cannot be read: a person then decides.
    pub(crate) fn of_run(repo: &Repo, st: &RunState) -> Option<Self> {
        if st.eval {
            return None;
        }
        let base = crate::signals::trusted_run_base(repo, st).ok()??;
        let policy = adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok()?;
        let table = policy.human_gates?;
        let diff = adlc_signals::diff_between(&repo.top, &base, "HEAD").ok()?;
        let rules = adlc_signals::diff_rules(&diff, &policy.rules);
        let diff_signals = rules
            .raised
            .iter()
            .map(|signal| signal.id)
            .chain(rules.undecided.iter().map(|unsure| unsure.id))
            .collect();
        Some(Self {
            table,
            diff_signals,
            changed: diff.files.into_iter().map(|file| file.path).collect(),
            planned: planned_paths(repo, st),
            grant: crate::grant::held(repo, st),
        })
    }

    fn scope(&self) -> Option<&adlc_signals::grants::Grant> {
        self.grant.as_ref().map(|held| &held.grant)
    }

    /// The personal level of the run's standing grant, if it carries one.
    fn level(&self) -> Option<adlc_signals::gates::Level> {
        self.scope().and_then(|grant| grant.personal_level)
    }

    /// The lowest gate value that a `paths` entry sets for `gate` through the plan's change
    /// list, when it is below the gate's value under the run's grant: the table value, as
    /// the grant's personal level raises it. A plan without a change list meets every
    /// entry, so any cap then holds. `None`: the plan meets no cap of `gate`.
    fn planned_cap(&self, gate: &str) -> Option<GateValue> {
        let value = self.table.value_under(gate, &[], self.level());
        self.table
            .paths
            .iter()
            .filter(|rule| rule.gate < value)
            .filter(|rule| {
                self.planned.is_empty()
                    || rule.paths.iter().any(|pattern| {
                        self.planned
                            .iter()
                            .any(|planned| may_overlap(pattern, planned))
                    })
            })
            .map(|rule| rule.gate)
            .min()
    }

    /// Whether the plan's change list meets a `floorPaths` entry or `.adlc/` outside the
    /// run's own folder. A plan without a change list meets none: the diff check holds.
    fn plans_floor_path(&self, st: &RunState) -> bool {
        let own = format!(".adlc/changes/{}/", st.run);
        self.planned.iter().any(|planned| {
            (may_overlap(".adlc/**", planned) && !planned.starts_with(&own))
                || self.table.floor_paths.iter().any(|pattern| {
                    may_overlap(pattern, planned)
                        || may_overlap(&format!("{}/**", pattern.trim_end_matches('/')), planned)
                })
        })
    }

    /// Who settles `gate` in this run without a person, if anyone. A cap that the plan's
    /// change list meets holds as a cap that the diff meets.
    pub(crate) fn settles(&self, gate: &str) -> Option<Settles> {
        let settles = self.table.settles(gate, &self.changed, self.scope())?;
        match self.planned_cap(gate) {
            None | Some(GateValue::Policy) => Some(settles),
            Some(GateValue::Grant) => (settles == Settles::Grant
                || self.scope().is_some_and(|grant| grant.covers(gate)))
            .then_some(Settles::Grant),
            Some(GateValue::Person) => None,
        }
    }

    /// Whether the rules settle `gate` in this run, with or without the grant.
    pub(crate) fn decides(&self, gate: &str) -> bool {
        self.settles(gate).is_some()
    }

    /// Whether the rules may approve a plan with these plan-approval gates.
    pub(crate) fn allows_approval(&self, gates: &[String]) -> bool {
        !gates.is_empty() && gates.iter().all(|gate| self.settles(gate).is_some())
    }

    /// Who settles a decision after the plan in this run: the policy `answer` to
    /// `question` on the floor gate `gate`. Only the run's grant opens it, never in a run
    /// that changes the gate policy: its signals, the base's `floorPaths` or a change
    /// under `.adlc/` outside the run's own folder. A run that changes the trust root also
    /// needs the grant to open `trustRoot` ([`adlc_signals::gates::Effective::keeps_decisions`]).
    /// Any doubt, such as an unreadable signal file, leaves it with a person.
    pub(crate) fn settles_decision(
        &self,
        repo: &Repo,
        st: &RunState,
        gate: &str,
        question: &str,
        answer: &str,
    ) -> Option<Settles> {
        if self.changes_floor_path(st) || self.plans_floor_path(st) {
            return None;
        }
        let signals = self.run_signals(repo, st)?;
        self.table
            .settles_decision(
                gate,
                question,
                answer,
                &self.changed,
                &signals,
                self.scope(),
            )
            .filter(|_| {
                self.planned_cap(gate)
                    .is_none_or(|cap| cap >= GateValue::Grant)
            })
    }

    /// Whether the run's diff changes a `floorPaths` entry or `.adlc/` outside the run's
    /// own folder. Then every decision after the plan needs a person.
    fn changes_floor_path(&self, st: &RunState) -> bool {
        let own = format!(".adlc/changes/{}/", st.run);
        self.changed.iter().any(|path| {
            (path.starts_with(".adlc/") && !path.starts_with(&own))
                || self
                    .table
                    .floor_paths
                    .iter()
                    .any(|pattern| adlc_paths::glob::matches(pattern, path))
        })
    }

    /// The run's recorded signals and the signals that the base's rules raise on the
    /// diff, so an edited signal file never hides a trust-root change. `None` when the
    /// signal file cannot be read or holds an unknown signal.
    fn run_signals(&self, repo: &Repo, st: &RunState) -> Option<Vec<adlc_signals::SignalId>> {
        let mut signals = crate::signals::load(&state::run_dir(&repo.common_dir, &st.run))
            .ok()??
            .signals
            .ids()
            .iter()
            .map(|id| adlc_signals::SignalId::parse(id))
            .collect::<Option<Vec<_>>>()?;
        signals.extend(self.diff_signals.iter().copied());
        Some(signals)
    }

    /// Marks the model approver's packet of a decision after the plan when the run
    /// changes a trust root, so that the model approver knows it. Only the `trustRoot`
    /// gate opens such a decision. An unreadable signal file marks it too.
    pub(crate) fn mark_trust_root(&self, repo: &Repo, st: &RunState, packet: &mut Value) {
        if self
            .run_signals(repo, st)
            .is_none_or(|signals| signals.contains(&adlc_signals::SignalId::TrustRootChange))
        {
            packet["trustRootChange"] = json!(true);
        }
    }

    /// Why the changed paths now cap `gate`: the first changed path whose `paths` entry is
    /// below the gate's value under the run's grant. `None` when no entry caps it.
    fn cap_reason(&self, gate: &str) -> Option<(GateValue, String)> {
        self.table
            .path_cap_under(gate, &self.changed, self.level())
            .map(|(path, value)| {
                (
                    value,
                    format!(
                        "humanGates.paths caps `{gate}` at `{}` for the changed path `{path}`",
                        value.as_str()
                    ),
                )
            })
    }

    /// Why a plan approval by the policy on `gates` no longer holds for the changed paths.
    /// It has lapsed when the policy may approve the gates for no path, but not for the
    /// paths that the run changed. `None` while it holds.
    fn approval_lapse(&self, gates: &[String]) -> Option<String> {
        let scope = self.scope();
        if !self.table.allows_approval_with(gates, &[], scope)
            || self.table.allows_approval_with(gates, &self.changed, scope)
        {
            return None;
        }
        let reason = gates
            .iter()
            .find_map(|gate| self.cap_reason(gate))
            .map_or_else(
                || "a `humanGates.paths` entry keeps it with a person for the changed paths".into(),
                |(_, reason)| reason,
            );
        Some(format!(
            "The human gate policy approved the plan, but {reason}."
        ))
    }

    /// Why a decision after the plan by the policy on the floor gate `gate` no longer holds
    /// for the changed paths: a `paths` entry caps the gate below `grant`, or the grant
    /// opens the gate for no path but not for the paths that the run changed. `None` while
    /// it holds.
    fn decision_lapse(&self, gate: &str) -> Option<String> {
        let scope = self.scope();
        let cap = self.cap_reason(gate);
        let opened = self.table.settles(gate, &[], scope) == Some(Settles::Grant);
        let holds = self.table.settles(gate, &self.changed, scope) == Some(Settles::Grant);
        let reason = match cap {
            Some((value, reason)) if value < GateValue::Grant || (opened && !holds) => reason,
            None if opened && !holds => {
                "a `humanGates.paths` entry keeps it with a person for the changed paths".into()
            }
            _ => return None,
        };
        Some(format!(
            "The human gate policy decided `{gate}` after the plan, but {reason}."
        ))
    }

    /// The id of the grant that a decision on these gates uses, if the grant opens one.
    pub(crate) fn grant_for(&self, gates: &[String]) -> Option<&str> {
        let held = self.grant.as_ref()?;
        gates
            .iter()
            .any(|gate| self.settles(gate) == Some(Settles::Grant))
            .then_some(held.id.as_str())
    }
}

/// The plan's change list: the `scope` entries of the run's ticket in the working tree.
/// Empty when the ticket is missing or unreadable.
fn planned_paths(repo: &Repo, st: &RunState) -> Vec<String> {
    std::fs::read(
        repo.top
            .join(format!(".adlc/changes/{}/ticket.json", st.run)),
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    .and_then(|ticket| {
        ticket["scope"].as_array().map(|scope| {
            scope
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                // `./` alone names the whole repository, as `.` does.
                .map(|entry| match entry.trim_start_matches("./") {
                    "" => ".".to_string(),
                    rest => rest.to_string(),
                })
                .collect()
        })
    })
    .unwrap_or_default()
}

/// Whether a path under the glob `pattern` may also be under the plan entry `planned`,
/// a path or a glob. A path entry meets the pattern when the pattern matches it, or else
/// when it may be a folder that holds a matching path: it then counts as the glob
/// `<entry>/**`, and `.` as the whole repository. For a glob, the literal parts before
/// the first wildcard must not part ways, so any doubt counts as a match.
fn may_overlap(pattern: &str, planned: &str) -> bool {
    const WILD: &[char] = &['*', '?', '[', '{'];
    let literal =
        |glob: &str| -> String { glob[..glob.find(WILD).unwrap_or(glob.len())].to_lowercase() };
    let parts = |a: String, b: String| a.starts_with(&b) || b.starts_with(&a);
    if planned.contains(WILD) {
        return parts(literal(pattern), literal(planned));
    }
    let folder = planned.trim_end_matches('/');
    if folder.is_empty() || folder == "." {
        return true;
    }
    adlc_paths::glob::matches(pattern, planned)
        || adlc_paths::glob::matches(pattern, &format!("{folder}/"))
        || pattern
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
        || (pattern.contains(WILD) && parts(literal(pattern), format!("{folder}/").to_lowercase()))
}

/// Why a policy decision of this run no longer holds for the change as it is now, or
/// `None` while each holds. The core checks again at each `done` after the plan:
/// - a plan approval by the policy, when a `paths` entry now caps one of the plan's
///   approval gates for a path that the run changed;
/// - a decision after the plan by the policy since that approval, when the run now
///   changes a floor path or `.adlc/` outside its own folder, or a `paths` entry caps the
///   decision's gate below `grant`.
///
/// A decision made before the path changed did not see it, and the gate refuses it.
pub(crate) fn lapsed(
    repo: &Repo,
    st: &RunState,
    signals: &[adlc_signals::SignalId],
) -> Option<String> {
    if st.eval || st.status != RunStatus::Open {
        return None;
    }
    let policy = Policy::of_run(repo, st)?;
    let approval = st
        .answers
        .iter()
        .rposition(|answer| answer.question.starts_with("approval-"))?;
    let (commit, _) = adlc_evidence::read_chain(&repo.top, &st.run)
        .ok()?
        .into_iter()
        .rev()
        .find(|(_, bytes)| {
            serde_json::from_slice::<adlc_evidence::Statement>(bytes).is_ok_and(|statement| {
                statement.predicate.step == "plan-approval"
                    && statement.predicate.eval == st.eval
                    && statement.predicate.result == adlc_evidence::StepResult::Pass
            })
        })?;
    let decided = decisions(repo, st);
    if adlc_evidence::actor(&repo.top, &commit).ok()? == "policy" {
        // The gates that the policy approved, and any that the run's signals add now.
        let question = st.answers[approval].question.as_str();
        let mut gates: Vec<String> = decided
            .iter()
            .filter(|decision| decision["question"] == question)
            .filter_map(|decision| decision["gate"].as_str().map(str::to_owned))
            .collect();
        for gate in adlc_signals::gates::approval_gates(signals) {
            if !gates.contains(&gate) {
                gates.push(gate);
            }
        }
        if let Some(reason) = policy.approval_lapse(&gates) {
            return Some(reason);
        }
    }
    let after: Vec<&str> = st.answers[approval + 1..]
        .iter()
        .filter(|answer| answer.by == AnswerBy::Policy)
        .map(|answer| answer.question.as_str())
        .collect();
    let gates: Vec<&str> = decided
        .iter()
        .filter(|decision| after.contains(&decision["question"].as_str().unwrap_or_default()))
        .filter_map(|decision| decision["gate"].as_str())
        .filter(|gate| adlc_signals::gates::DECISION_GATES.contains(gate))
        .collect();
    if gates.is_empty() {
        return None;
    }
    let own = format!(".adlc/changes/{}/", st.run);
    if let Some(path) = policy.changed.iter().find(|path| {
        (path.starts_with(".adlc/") && !path.starts_with(&own))
            || policy
                .table
                .floor_paths
                .iter()
                .any(|pattern| adlc_paths::glob::matches(pattern, path))
    }) {
        return Some(format!(
            "The human gate policy decided `{}` after the plan, but the run now changes `{path}`, which keeps every decision after the plan with a person.",
            gates[0]
        ));
    }
    gates.iter().find_map(|gate| policy.decision_lapse(gate))
}

/// The approval notice of a plan approval that reopened because a policy decision no
/// longer holds ([`lapsed`]). Empty when every policy decision holds.
pub(crate) fn lapsed_notice(repo: &Repo, st: &RunState) -> String {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    // The decision's own logged gates suffice; the run's signals may add more.
    let ids: Vec<adlc_signals::SignalId> = crate::signals::load(&dir)
        .ok()
        .flatten()
        .map(|run| run.signals.iter().map(|signal| signal.id).collect())
        .unwrap_or_default();
    lapsed(repo, st, &ids).map_or_else(String::new, |reason| {
        format!(
            "\n\n#### A policy decision no longer holds\n{reason} The end gate refuses that decision for this change, even after a person approves. Revert the change to that path, or stop this run and start a new one.",
        )
    })
}

/// The gate that decides `question`, when the policy can ever settle it.
pub(crate) fn gate(question: &str) -> Option<&'static str> {
    if crate::answer_choice::is_planner_question(question) {
        Some(QUESTIONS)
    } else if question.starts_with("handover-") {
        Some(HANDOVER)
    } else {
        None
    }
}

fn is_retry(text: &str) -> bool {
    matches!(text, "retry" | crate::second_opinion_step::ANOTHER_ROUND)
}

/// The decisions the policy made in this run, in order (contract §7.2, `status`). A
/// plan approval gives one entry for each of its gates. A decision after the plan also
/// has `reason`: why it was needed.
pub(crate) fn decisions(repo: &Repo, st: &RunState) -> Vec<Value> {
    let log = std::fs::read_to_string(state::run_dir(&repo.common_dir, &st.run).join("log.jsonl"))
        .unwrap_or_default();
    type Logged = (
        String,
        String,
        Option<String>,
        Vec<&'static str>,
        Option<String>,
        Option<String>,
    );
    let mut gates: Vec<Logged> = Vec::new();
    for event in log
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
    {
        // A decision that failed before its statement voids the line it logged first.
        if event["event"] == "policy-skipped" && event["void"] == true {
            if let Some(last) = gates
                .iter()
                .rposition(|(question, ..)| event["question"] == question.as_str())
            {
                gates.remove(last);
            }
            continue;
        }
        if event["event"] != "policy-decision" {
            continue;
        }
        let logged = (|| {
            Some((
                event["question"].as_str()?.to_owned(),
                event["gate"].as_str()?.to_owned(),
                event["grant"].as_str().map(str::to_owned),
                logged_approvers(&event),
                event["reason"].as_str().map(str::to_owned),
                event["answer"].as_str().map(str::to_owned),
            ))
        })();
        gates.extend(logged);
    }
    let policy: Vec<_> = st
        .answers
        .iter()
        .filter(|answer| answer.by == AnswerBy::Policy)
        .collect();
    policy
        .iter()
        .enumerate()
        .flat_map(|(position, answer)| {
            // The logged decision on this question with this answer, so that a handover's
            // `another round` and a later `accept` keep their own gates. A question such
            // as a re-freeze stage can be decided more than once in a run: the n-th such
            // answer takes the n-th such event, or the latest one when the log has fewer.
            let on_question = |(question, ..): &&Logged| *question == answer.question;
            let same = |logged: &&Logged| {
                on_question(logged) && logged.5.as_deref() == Some(answer.text.as_str())
            };
            let nth = policy[..position]
                .iter()
                .filter(|earlier| {
                    earlier.question == answer.question && earlier.text == answer.text
                })
                .count();
            let (gate, grant, approvers, reason) = gates
                .iter()
                .filter(same)
                .nth(nth)
                .or_else(|| gates.iter().rev().find(same))
                .or_else(|| gates.iter().rev().find(on_question))
                .map_or(
                    ("unknown", None, &[][..], None),
                    |(_, gate, grant, approvers, reason, _)| {
                        (
                            gate.as_str(),
                            grant.as_deref(),
                            approvers.as_slice(),
                            reason.as_deref(),
                        )
                    },
                );
            gate.split(", ")
                .enumerate()
                .map(|(index, gate)| {
                    let approver = approvers.get(index).copied().unwrap_or(APPROVER);
                    let mut decision = json!({"gate":gate,"question":answer.question,"answer":answer.text,"by":"policy","approver":approver,"at":answer.at});
                    if let Some(grant) = grant {
                        decision["grant"] = json!(grant);
                    }
                    if let Some(reason) = reason {
                        decision["reason"] = json!(reason);
                    }
                    decision
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The approver of each gate of a logged decision, in gate order. A model decision
/// that predates per-gate approvers names `model` for every gate.
fn logged_approvers(event: &Value) -> Vec<&'static str> {
    let named = |value: &Value| {
        if value == crate::approver::MODEL {
            crate::approver::MODEL
        } else {
            APPROVER
        }
    };
    let count = event["gate"]
        .as_str()
        .map_or(1, |gate| gate.split(", ").count());
    match event["approvers"].as_array() {
        Some(list) => list.iter().map(named).collect(),
        None => vec![named(&event["approver"]); count],
    }
}

/// The `gate-record` of a run's closing statement (contract §9.2). `None` when the run
/// base has no `humanGates` section and the policy decided nothing, so such a run keeps
/// its bytes.
pub(crate) fn record(repo: &Repo, st: &RunState) -> Option<adlc_signals::gates::Record> {
    use adlc_signals::gates::{Counts, Decision, RECORD_SCHEMA, Record};
    let decided = st
        .answers
        .iter()
        .any(|answer| answer.by == AnswerBy::Policy);
    if st.eval || !(decided || base_has_section(repo, st)) {
        return None;
    }
    let count = |by: &[AnswerBy]| st.answers.iter().filter(|a| by.contains(&a.by)).count() as u64;
    let decisions = decisions(repo, st);
    // A policy answer counts under the grant when its decision used the grant.
    let granted = st
        .answers
        .iter()
        .filter(|answer| answer.by == AnswerBy::Policy)
        .filter(|answer| {
            decisions.iter().any(|decision| {
                decision["question"] == answer.question.as_str() && decision["grant"].is_string()
            })
        })
        .count() as u64;
    Some(Record {
        schema: RECORD_SCHEMA.into(),
        counts: Counts {
            person: count(&[AnswerBy::Owner, AnswerBy::Away]),
            policy: count(&[AnswerBy::Policy]) - granted,
            grant: granted,
            proxy: count(&[AnswerBy::Proxy]),
        },
        decisions: decisions
            .into_iter()
            .map(|decision| Decision {
                gate: decision["gate"].as_str().unwrap_or_default().into(),
                question: decision["question"].as_str().unwrap_or_default().into(),
                answer: decision["answer"].as_str().unwrap_or_default().into(),
                approver: decision["approver"].as_str().unwrap_or(APPROVER).into(),
                grant: decision["grant"].as_str().map(str::to_owned),
                reason: decision["reason"].as_str().map(str::to_owned),
            })
            .collect(),
    })
}

fn base_has_section(repo: &Repo, st: &RunState) -> bool {
    crate::signals::trusted_run_base(repo, st)
        .ok()
        .flatten()
        .and_then(|base| adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok())
        .is_some_and(|policy| policy.human_gates.is_some())
}

/// One line per policy decision, for a notice or the finished reply.
pub(crate) fn summary(repo: &Repo, st: &RunState) -> Option<String> {
    let items: Vec<String> = decisions(repo, st)
        .iter()
        .map(|decision| {
            format!(
                "{} ({}{}): {}",
                decision["question"].as_str().unwrap_or_default(),
                decision["gate"].as_str().unwrap_or("unknown gate"),
                decision["grant"]
                    .as_str()
                    .map_or_else(String::new, |grant| format!(", grant {grant}")),
                decision["answer"].as_str().unwrap_or_default()
            )
        })
        .collect();
    (!items.is_empty()).then(|| items.join("; "))
}

/// The "Decided without you" list of the finished reply: each policy decision, then each
/// away answer marked `person (away)`, in answer order. Away answers count as a person's.
/// `None` when the policy decided nothing, so a run without it keeps its reply.
pub(crate) fn without_you(repo: &Repo, st: &RunState) -> Option<String> {
    let policy = decisions(repo, st);
    if policy.is_empty() {
        return None;
    }
    let items: Vec<String> = st
        .answers
        .iter()
        .flat_map(|answer| match answer.by {
            AnswerBy::Policy => policy
                .iter()
                .filter(|decision| decision["question"] == answer.question.as_str())
                .map(|decision| {
                    format!(
                        "{} ({}, {}): {}",
                        answer.question,
                        decision["gate"].as_str().unwrap_or("unknown gate"),
                        decision["grant"]
                            .as_str()
                            .map_or_else(|| "policy".to_string(), |grant| format!("grant {grant}")),
                        answer.text
                    )
                })
                .collect(),
            AnswerBy::Away => vec![format!(
                "{} ({}, person (away)): {}",
                answer.question,
                gate(&answer.question).unwrap_or("unknown gate"),
                answer.text
            )],
            _ => vec![],
        })
        .collect();
    (!items.is_empty()).then(|| items.join("; "))
}

/// The notice of a reply after the policy settled a question.
pub(crate) fn notice(repo: &Repo, st: &RunState) -> Option<String> {
    let decided = summary(repo, st)
        .map(|items| format!("Decided without you by the human gate policy: {items}."));
    let stopped = st
        .stopped
        .as_ref()
        .filter(|stopped| stopped["by"] == "policy")
        .and_then(|stopped| stopped["reason"].as_str())
        .map(|reason| {
            format!("The run stopped: {reason} Start a new run when a person can answer.")
        });
    match (decided, stopped) {
        (Some(decided), Some(stopped)) => Some(format!("{decided} {stopped}")),
        (decided, stopped) => decided.or(stopped),
    }
}

struct PolicySettler<'a> {
    engine: &'a Engine,
    policy: &'a Policy,
    /// The end of the model approver's time. Only `done` asks the model approver.
    deadline: Option<std::time::Instant>,
    provider: Option<&'a dyn adlc_models::Provider>,
    /// The approver of the decision that `choose` returned.
    approver: adlc_evidence::Approver,
    /// The questions that wait for the model approver in a later `done`.
    pending: Vec<String>,
    /// The first escalation that the run log could not record.
    unrecorded: Option<Refusal>,
    /// The floor gate and the reason of the decision after the plan that `choose`
    /// returned, if it returned one.
    floor: Option<(&'static str, String)>,
    /// The current decision logged its `policy-decision` line before its statement.
    intent: bool,
    /// The current decision's statement is in the chain. A failure after it keeps the
    /// policy answer, so the state and the chain agree.
    signed: bool,
}

impl PolicySettler<'_> {
    /// Rules, then model. The rules chose `choice` for `q`. When the run's grant opens
    /// one of `gates`, the model approver must also approve it, or a person decides. The
    /// model approver never sees a decision that the rules keep for a person.
    fn after_rules(
        &mut self,
        repo: &Repo,
        st: &RunState,
        q: &Question,
        gates: &[String],
        choice: Choice,
        packet: impl FnOnce() -> Value,
    ) -> Choice {
        self.approver = adlc_evidence::Approver::Rules;
        let model = gates.iter().any(|gate| {
            adlc_signals::gates::approver(self.policy.settles(gate)) == crate::approver::MODEL
        });
        if !model {
            return choice;
        }
        if crate::approver::escalated(repo, st, &q.id) {
            return Choice::Leave;
        }
        let Some(deadline) = self.deadline else {
            self.pending.push(q.id.clone());
            return Choice::Leave;
        };
        match crate::approver::decide(repo, st, self.provider, deadline, &packet()) {
            crate::approver::Verdict::Approve => {
                self.approver = adlc_evidence::Approver::Model;
                choice
            }
            crate::approver::Verdict::Later => {
                self.pending.push(q.id.clone());
                Choice::Leave
            }
            crate::approver::Verdict::Escalate(cause) => {
                if let Err(refusal) = crate::approver::log_escalation(repo, st, &q.id, gates, cause)
                {
                    self.unrecorded.get_or_insert(refusal);
                }
                Choice::Leave
            }
        }
    }

    /// The model approver's packet: data only, no repository settings or tools.
    fn packet(&self, st: &RunState, q: &Question, gates: &[String], decision: Value) -> Value {
        json!({
            "request": st.request,
            "gates": gates,
            "question": {"id": q.id, "text": q.text, "options": q.options},
            "decision": decision,
            "changedPaths": self.policy.changed,
        })
    }

    /// The waiver that the rules choose for `not-run-<step>`: `continue`, with a waiver of
    /// the step's latest `not-run` statement. Only for a waivable step without a waiver,
    /// and only when the run's grant opens the step's waiver gate. Returns the gate and
    /// the `not-run` reason.
    fn waiver(&self, repo: &Repo, st: &RunState, q: &Question) -> Option<(&'static str, String)> {
        let step = q.id.strip_prefix("not-run-")?;
        if !adlc_evidence::WAIVABLE_STEPS.contains(&step)
            || !q.options.iter().any(|o| o == "continue")
        {
            return None;
        }
        let target = adlc_evidence::waiver_target(&repo.top, &st.run, step).ok()??;
        if target.existing.is_some() {
            return None;
        }
        let gate = adlc_signals::gates::waiver_gate(step, &target.reason);
        (self
            .policy
            .settles_decision(repo, st, gate, &q.id, "continue")
            == Some(Settles::Grant))
        .then_some((gate, target.reason))
    }

    /// The review decision that the rules choose at a review's owner handover: `accept`,
    /// only at a rounds limit (the options offer `another round`) that the `handover` gate
    /// no longer settles, and only when the run's grant opens `reviewDecision`. A
    /// stop-only handover, such as a dismissed high finding, stays with a person. The
    /// rules never restart a review. Returns the handover's reason and its findings.
    fn review_accept(&self, repo: &Repo, st: &RunState, q: &Question) -> Option<(String, Value)> {
        let step = q.id.strip_prefix("handover-")?;
        if !crate::second_opinion_step::review_like(step)
            || !q
                .options
                .iter()
                .any(|o| o == crate::second_opinion_step::ANOTHER_ROUND)
        {
            return None;
        }
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let review = crate::second_opinion_step::load(&dir, step)
            .ok()?
            .filter(adlc_review::state::State::waiting_owner)?;
        (self.policy.settles_decision(
            repo,
            st,
            adlc_signals::gates::REVIEW_DECISION,
            &q.id,
            "accept",
        ) == Some(Settles::Grant))
        .then(|| {
            (
                review.owner_reason.clone().unwrap_or_default(),
                json!(review.confirmed),
            )
        })
    }

    /// What the rules alone choose for a planner question or a handover.
    fn rules(&self, repo: &Repo, st: &RunState, q: &Question) -> Choice {
        match gate(&q.id) {
            Some(QUESTIONS) if self.policy.decides(QUESTIONS) => {
                // Only validated planner questions with a valid recommendation, as for away answers.
                let eligible = self.engine.eligible_away_questions(st, repo, None);
                match q.recommended.as_deref() {
                    Some(text)
                        if eligible.iter().any(|e| e.id == q.id)
                            && !text.trim().is_empty()
                            && (q.options.is_empty() || q.options.iter().any(|o| o == text)) =>
                    {
                        Choice::Answer {
                            policy: APPROVER,
                            text: text.into(),
                            cause: None,
                        }
                    }
                    _ => Choice::Leave,
                }
            }
            Some(HANDOVER) if self.policy.decides(HANDOVER) => {
                // One retry for each handover; then a person decides.
                let used = st
                    .answers
                    .iter()
                    .any(|a| a.by == AnswerBy::Policy && a.question == q.id && is_retry(&a.text));
                match ["retry", crate::second_opinion_step::ANOTHER_ROUND]
                    .into_iter()
                    .find(|option| q.options.iter().any(|o| o == option))
                {
                    Some(text) if !used => Choice::Answer {
                        policy: APPROVER,
                        text: text.into(),
                        cause: None,
                    },
                    _ => Choice::Leave,
                }
            }
            _ => Choice::Leave,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn log(
        &self,
        repo: &Repo,
        st: &RunState,
        gate: &str,
        q: &Question,
        answer: &str,
        grant: Option<&str>,
        reason: Option<&str>,
    ) -> Result<(), Refusal> {
        let at = st.answers.last().map_or(0, |a| a.at);
        self.log_at(repo, st, at, gate, q, answer, grant, reason)
    }

    /// Like [`Self::log`], at `at`: the time of the answer that the decision records.
    #[allow(clippy::too_many_arguments)]
    fn log_at(
        &self,
        repo: &Repo,
        st: &RunState,
        at: u64,
        gate: &str,
        q: &Question,
        answer: &str,
        grant: Option<&str>,
        reason: Option<&str>,
    ) -> Result<(), Refusal> {
        let mut event = json!({"ts":at,"event":"policy-decision","gate":gate,"question":q.id,"answer":answer,"by":"policy","approver":self.approver.as_str()});
        if let Some(grant) = grant {
            event["grant"] = json!(grant);
        }
        if let Some(reason) = reason {
            event["reason"] = json!(reason);
        }
        // Rules, then model, gate by gate: in a plan approval that the model approved,
        // a gate that the rules settle alone keeps the approver `rules`.
        if self.approver == adlc_evidence::Approver::Model {
            let approvers: Vec<&str> = gate
                .split(", ")
                .map(
                    |gate| match adlc_signals::gates::approver(self.policy.settles(gate)) {
                        crate::approver::MODEL => crate::approver::MODEL,
                        _ => APPROVER,
                    },
                )
                .collect();
            event["approvers"] = json!(approvers);
        }
        state::append_log(&state::run_dir(&repo.common_dir, &st.run), &event).map_err(|_| {
            Refusal::new(
                "state-io",
                "Cannot log the policy decision.",
                "Make the run log writable, then retry.",
            )
        })
    }
}

impl Settler for PolicySettler<'_> {
    fn by(&self) -> AnswerBy {
        AnswerBy::Policy
    }

    /// The flags describe one decision. A turn whose recording fails before `answered`
    /// must not read the flags of the decision before it.
    fn turn(&mut self) {
        self.intent = false;
        self.signed = false;
    }

    fn choose(&mut self, repo: &Repo, st: &RunState, q: &Question) -> Choice {
        if q.id.starts_with("approval-") {
            return match crate::approve::policy_approvable(
                repo,
                st,
                &self.engine.table,
                self.policy,
            ) {
                Ok(Some((covered, gates))) => {
                    let plan = json!({
                        "answer": "approve",
                        "plan": {
                            "intent": covered.intent,
                            "doneWhen": covered.done_when,
                            "behaviorChoices": covered.behavior_choices,
                            "outOfScope": covered.out_of_scope,
                            "knownGaps": covered.known_gaps,
                            "changedTests": covered.changed_tests,
                            "outsideStates": covered.outside_states,
                            "decisions": covered.decisions,
                        }
                    });
                    let packet = self.packet(st, q, &gates, plan);
                    self.after_rules(repo, st, q, &gates, Choice::Approve, || packet)
                }
                _ => Choice::Leave,
            };
        }
        self.floor = None;
        if let Some((gate, reason)) = self.waiver(repo, st, q) {
            let gates = [gate.to_string()];
            let step = q.id.trim_start_matches("not-run-");
            let mut packet = self.packet(
                st,
                q,
                &gates,
                json!({"answer": "continue", "waive": {"step": step, "reason": reason}}),
            );
            self.policy.mark_trust_root(repo, st, &mut packet);
            let choice = Choice::Answer {
                policy: APPROVER,
                text: "continue".into(),
                cause: None,
            };
            let choice = self.after_rules(repo, st, q, &gates, choice, || packet);
            if matches!(choice, Choice::Answer { .. }) {
                self.floor = Some((gate, reason));
            }
            return choice;
        }
        let choice = self.rules(repo, st, q);
        if matches!(choice, Choice::Leave)
            && let Some((reason, findings)) = self.review_accept(repo, st, q)
        {
            let gate = adlc_signals::gates::REVIEW_DECISION;
            let gates = [gate.to_string()];
            let mut packet = self.packet(
                st,
                q,
                &gates,
                json!({"answer": "accept", "reason": reason, "findings": findings}),
            );
            self.policy.mark_trust_root(repo, st, &mut packet);
            let choice = Choice::Answer {
                policy: APPROVER,
                text: "accept".into(),
                cause: None,
            };
            let choice = self.after_rules(repo, st, q, &gates, choice, || packet);
            if matches!(choice, Choice::Answer { .. }) {
                self.floor = Some((gate, reason));
            }
            return choice;
        }
        match (&choice, gate(&q.id)) {
            (Choice::Answer { text, .. }, Some(gate)) => {
                let gates = [gate.to_string()];
                let packet = self.packet(st, q, &gates, json!({"answer": text}));
                self.after_rules(repo, st, q, &gates, choice, || packet)
            }
            _ => choice,
        }
    }

    fn approve(&mut self, repo: &Repo, st: &mut RunState, q: &Question) -> Result<(), Refusal> {
        self.intent = false;
        self.signed = false;
        // The decision's log line comes first: a signed statement always has it.
        let at = crate::engine::now_millis();
        let mut intent = false;
        let mut signed = false;
        let this = &*self;
        let approved = crate::approve::approve_policy(
            repo,
            st,
            &this.engine.table,
            this.policy,
            this.approver,
            at,
            &mut |st, gates| {
                let grant = this.policy.grant_for(gates);
                this.log_at(repo, st, at, &gates.join(", "), q, "approve", grant, None)?;
                intent = true;
                Ok(())
            },
            &mut signed,
        );
        self.intent = intent;
        self.signed = signed;
        approved.map(|_| ())
    }

    fn answered(
        &mut self,
        repo: &Repo,
        st: &mut RunState,
        q: &Question,
        _policy: &str,
        text: &str,
        _cause: Option<&'static str>,
    ) -> Result<(), Refusal> {
        self.intent = false;
        self.signed = false;
        if let Some((gate, reason)) = self.floor.take() {
            // Only the model approver's `approve` reaches here for a floor gate.
            if self.approver != adlc_evidence::Approver::Model {
                return Err(Refusal::new(
                    "policy-approval",
                    "The model approver did not approve this decision.",
                    "Ask the owner to decide.",
                ));
            }
            let grant = self.policy.grant_for(&[gate.to_string()]);
            // The decision's log line comes first: a signed waiver always has it.
            self.log(repo, st, gate, q, text, grant, Some(&reason))?;
            self.intent = true;
            if gate == adlc_signals::gates::REVIEW_DECISION {
                let step = q.id.trim_start_matches(crate::engine::HANDOVER_PREFIX);
                adlc_review::step::decide_kind(
                    &state::run_dir(&repo.common_dir, &st.run),
                    adlc_review::step::Kind::for_step(step),
                    adlc_review::step::OwnerDecision::Accept,
                )
                .map_err(|message| {
                    Refusal::new("state-unreadable", message, "Call next, then retry.")
                })?;
            } else {
                let step = q.id.trim_start_matches("not-run-");
                let mut signed = false;
                let waived = crate::waive::waive_policy(repo, st, step, grant, &mut signed);
                self.signed = signed;
                waived?;
            }
            return Ok(());
        }
        let gate = gate(&q.id).unwrap_or("unknown");
        let grant = self.policy.grant_for(&[gate.to_string()]);
        self.log(repo, st, gate, q, text, grant, None)
    }

    fn stop(
        &mut self,
        _repo: &Repo,
        _st: &mut RunState,
        _q: &Question,
        _policy: &str,
        _reason: &str,
    ) {
        // The policy never stops a run; it leaves the question for a person.
    }

    fn fail(
        &mut self,
        repo: &Repo,
        st: &mut RunState,
        q: &Question,
        before: RunState,
        refusal: Refusal,
    ) -> Failure {
        let dir = state::run_dir(&repo.common_dir, &st.run);
        if std::mem::take(&mut self.signed) {
            // The statement is in the chain, with its logged decision: keep the policy
            // answer, so the state matches the chain. The reply names the failed write.
            self.intent = false;
            let _ = state::append_log(
                &dir,
                &json!({"ts":crate::engine::now_millis(),"event":"policy-incomplete","question":q.id,"code":refusal.code,"message":refusal.message}),
            );
            self.unrecorded.get_or_insert(refusal);
            return Failure::Leave;
        }
        // A failed policy decision never blocks a person: restore the question. A
        // decision that logged its line before it failed voids that line.
        *st = before;
        let mut skipped = json!({"ts":crate::engine::now_millis(),"event":"policy-skipped","question":q.id,"code":refusal.code,"message":refusal.message});
        if std::mem::take(&mut self.intent) {
            skipped["void"] = json!(true);
        }
        let _ = state::append_log(&dir, &skipped);
        Failure::Leave
    }

    fn limit(&mut self, _repo: &Repo, _st: &mut RunState, _q: &Question) {}
}

impl Engine {
    /// The human gates of `q` that need a person in this run: the gate of a planner
    /// question or a handover, or the plan-approval gates that neither the rules nor the
    /// run's grant settle. Empty for a question that no human gate covers.
    fn needed_gates(
        &self,
        repo: &Repo,
        st: &RunState,
        policy: &Policy,
        q: &Question,
    ) -> Vec<String> {
        if q.id.starts_with("approval-") {
            let signals =
                crate::signals::signal_ids(&state::run_dir(&repo.common_dir, &st.run), &self.table)
                    .unwrap_or_default();
            let gates = crate::approve::approval_gates(&signals).unwrap_or_default();
            let open: Vec<String> = gates
                .iter()
                .filter(|gate| !policy.decides(gate))
                .cloned()
                .collect();
            return if open.is_empty() { gates } else { open };
        }
        if let Some(step) = q.id.strip_prefix("not-run-")
            && adlc_evidence::WAIVABLE_STEPS.contains(&step)
        {
            // The waiver gate of the step's latest not-run statement.
            return adlc_evidence::waiver_target(&repo.top, &st.run, step)
                .ok()
                .flatten()
                .map(|target| {
                    vec![adlc_signals::gates::waiver_gate(step, &target.reason).to_string()]
                })
                .unwrap_or_default();
        }
        gate(&q.id)
            .map(|gate| vec![gate.to_string()])
            .unwrap_or_default()
    }

    /// Settles the open questions that the human gate policy decides. Returns whether
    /// the state changed. Real runs only. `deadline` is set only in `done`: only then
    /// does the model approver decide what a grant opens. An escalation that the run log
    /// cannot record is an error, after the rest of the settlement.
    pub(crate) fn settle_policy(
        &self,
        repo: &Repo,
        st: &mut RunState,
        deadline: Option<std::time::Instant>,
    ) -> Result<bool, Refusal> {
        if st.eval || st.status != RunStatus::Open || st.questions.is_empty() {
            return Ok(false);
        }
        let Some(policy) = Policy::of_run(repo, st) else {
            return Ok(false);
        };
        let before = st.answers.len();
        let mut pending = Vec::new();
        let mut unrecorded = None;
        if st.questions.iter().any(|q| {
            q.id.starts_with("approval-") || q.id.starts_with("not-run-") || gate(&q.id).is_some()
        }) {
            let provider = deadline.and_then(|deadline| {
                adlc_models::GatewayProvider::from_env()
                    .ok()
                    .map(|provider| provider.with_deadline(deadline))
            });
            let mut settler = PolicySettler {
                engine: self,
                policy: &policy,
                deadline,
                provider: provider.as_ref().map(|p| p as &dyn adlc_models::Provider),
                approver: adlc_evidence::Approver::Rules,
                pending: Vec::new(),
                unrecorded: None,
                floor: None,
                intent: false,
                signed: false,
            };
            self.settle(repo, st, &mut settler);
            pending = settler.pending;
            unrecorded = settler.unrecorded;
        }
        let changed = st.answers.len() != before;
        if changed && st.status == RunStatus::Open && st.questions.is_empty() {
            st.waiting_for = state::WaitingFor::Agent;
        }
        // `onPersonNeeded: stop`: a run that needs a person stops instead of waiting.
        // A question that waits for the model approver in `done` does not need a person yet.
        if policy.table.on_person_needed == adlc_signals::gates::OnPersonNeeded::Stop
            && st.status == RunStatus::Open
            && let Some(q) = st.questions.first().cloned()
            && !pending.contains(&q.id)
        {
            let gates = self.needed_gates(repo, st, &policy, &q);
            stop_for_person(repo, st, &q, &gates);
            return unrecorded.map_or(Ok(true), Err);
        }
        unrecorded.map_or(Ok(changed), Err)
    }
}

/// The reply budget of a `refreeze-tests` confirmation that the model approver may
/// decide: its deadline, plus time to apply the stage.
pub(crate) const REFREEZE_REPLY_LIMIT: std::time::Duration =
    crate::eval::OWNER_SETTLE_LIMIT.saturating_add(std::time::Duration::from_secs(10));

/// The human gate policy's answer to a `refreeze-tests` confirmation request, once its
/// stage passed the core's own checks (the rules). Under a person's grant that opens
/// `refreeze`, the model approver decides at once, within the owner-call deadline. On
/// `approve` the core applies the stage as the owner's confirmation would, records a
/// policy answer `refreeze-unlock` or `refreeze-accept` and returns the reply. `None`:
/// the owner's page decides, as without a policy.
pub(crate) fn refreeze(
    repo: &Repo,
    st: &RunState,
    params: &Value,
    reason: &str,
    digest: Option<&str>,
    detail: &str,
    announce: &mut dyn FnMut(crate::engine::ReplyBudget),
) -> Result<Option<Value>, Refusal> {
    use adlc_signals::gates::{REFREEZE, REFREEZE_ACCEPT, REFREEZE_UNLOCK};
    let (question, answer) = if params.get("files").is_some() {
        (REFREEZE_UNLOCK, "unlock")
    } else {
        (REFREEZE_ACCEPT, "accept")
    };
    let Some(policy) = Policy::of_run(repo, st) else {
        return Ok(None);
    };
    if policy.settles_decision(repo, st, REFREEZE, question, answer) != Some(Settles::Grant)
        || crate::approver::escalated(repo, st, question)
        || !refreezes_base_tests(repo, st, params)
        || (answer == "accept" && !whole_diff(repo, st))
    {
        return Ok(None);
    }
    let gates = [REFREEZE.to_string()];
    // The model approver can take up to its deadline. The harness must wait that long
    // for the reply, so the op announces a work budget before it asks.
    announce(crate::engine::ReplyBudget::Work(REFREEZE_REPLY_LIMIT));
    let deadline = std::time::Instant::now() + crate::eval::OWNER_SETTLE_LIMIT;
    let provider = adlc_models::GatewayProvider::from_env()
        .ok()
        .map(|provider| provider.with_deadline(deadline));
    let mut packet = json!({
        "request": st.request,
        "gates": gates,
        "question": {"id": question, "text": detail, "options": [answer, "keep frozen"]},
        "decision": {"answer": answer, "reason": reason, "files": params.get("files"), "digest": digest},
        "changedPaths": policy.changed,
    });
    policy.mark_trust_root(repo, st, &mut packet);
    match crate::approver::decide(
        repo,
        st,
        provider.as_ref().map(|p| p as &dyn adlc_models::Provider),
        deadline,
        &packet,
    ) {
        crate::approver::Verdict::Approve => {}
        crate::approver::Verdict::Later => return Ok(None),
        crate::approver::Verdict::Escalate(cause) => {
            crate::approver::log_escalation(repo, st, question, &gates, cause)?;
            return Ok(None);
        }
    }
    // Apply the stage under the run lock, as the owner's confirmation does.
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let _lock = state::lock(&dir)?;
    let shown = crate::confirm::state_digest(st);
    let mut st = state::load(&repo.common_dir, &st.run)?;
    if crate::confirm::state_digest(&st) != shown
        || st.status != RunStatus::Open
        || Policy::of_run(repo, &st)
            .and_then(|policy| policy.settles_decision(repo, &st, REFREEZE, question, answer))
            != Some(Settles::Grant)
    {
        return Ok(None);
    }
    let mut params = params.clone();
    params["reason"] = json!(reason);
    let mut reply = crate::refreeze::confirmed(
        repo,
        &mut st,
        &json!({"params": params, "planDigest": digest}),
    )?;
    let grant = policy.grant_for(&gates);
    if answer == "accept" {
        // The evidence keeps the grant and the diff that the model approver read, so the
        // gate sees exactly what the policy froze again.
        let Some((grant, refreeze)) = grant.zip(st.refreeze.as_mut()) else {
            return Ok(None);
        };
        let diff = adlc_evidence::refreeze_cut_diff(
            &repo.top,
            &refreeze.previous,
            "HEAD",
            &refreeze.files,
        );
        // The model approver must have read the whole change.
        if diff.is_empty() || diff.ends_with(adlc_evidence::REFREEZE_DIFF_CUT) {
            return Ok(None);
        }
        refreeze.policy = Some(adlc_evidence::RefreezePolicy {
            grant: grant.to_string(),
            diff,
        });
    }
    let at = crate::engine::now_millis();
    st.answers.push(state::Answer {
        question: question.into(),
        text: answer.into(),
        reply: None,
        by: AnswerBy::Policy,
        at,
    });
    let mut event = json!({"ts":at,"event":"policy-decision","gate":REFREEZE,"question":question,"answer":answer,"by":"policy","approver":crate::approver::MODEL,"reason":reason});
    if let Some(grant) = grant {
        event["grant"] = json!(grant);
    }
    state::append_log(&dir, &event).map_err(|_| {
        Refusal::new(
            "state-io",
            "Cannot log the policy decision.",
            "Make the run log writable, then retry.",
        )
    })?;
    reply["notice"] = json!(format!(
        "Decided without you by the human gate policy: {question} ({REFREEZE}, grant {}): {answer}.",
        grant.unwrap_or("unknown")
    ));
    crate::engine::persist(
        &dir,
        &st,
        &json!({"op":"confirm","kind":crate::refreeze::KIND,"stage":reply["refreeze"]["stage"],"by":"policy","approver":crate::approver::MODEL}),
        &reply,
        None,
    )?;
    Ok(Some(reply))
}

/// Whether the diff of the unlocked tests fits the cut, so the model approver reads all
/// of it. A longer diff goes to the owner's page.
fn whole_diff(repo: &Repo, st: &RunState) -> bool {
    st.refreeze.as_ref().is_some_and(|refreeze| {
        let diff = adlc_evidence::refreeze_cut_diff(
            &repo.top,
            &refreeze.previous,
            "HEAD",
            &refreeze.files,
        );
        !diff.is_empty() && !diff.ends_with(adlc_evidence::REFREEZE_DIFF_CUT)
    })
}

/// Whether every test file of a re-freeze request exists at the run's base: the policy
/// never re-freezes a test file that the change itself added. The unlock names its files;
/// the accept takes the unlocked ones. Any doubt is `false`, and the owner decides.
fn refreezes_base_tests(repo: &Repo, st: &RunState, params: &Value) -> bool {
    let files: Vec<String> = match params.get("files") {
        Some(files) => files
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| file.as_str().map(str::to_owned))
            .collect(),
        None => st
            .refreeze
            .as_ref()
            .map(|refreeze| refreeze.files.clone())
            .unwrap_or_default(),
    };
    let Some(base) = crate::signals::trusted_run_base(repo, st).ok().flatten() else {
        return false;
    };
    !files.is_empty()
        && adlc_evidence::regular_blobs(&repo.top, &base, &files)
            .is_ok_and(|blobs| files.iter().all(|file| blobs.contains_key(file)))
}

/// Stops the run because `q` needs a person and the base policy says `onPersonNeeded:
/// stop` (contract §12).
fn stop_for_person(repo: &Repo, st: &mut RunState, q: &Question, gates: &[String]) {
    st.status = RunStatus::Stopped;
    st.mark_stopped(state::step_id(
        &state::run_dir(&repo.common_dir, &st.run),
        st.open,
    ));
    st.waiting_for = state::WaitingFor::Agent;
    let gate_text = if gates.is_empty() {
        "no human gate lets the rules settle it".to_string()
    } else {
        format!("the human gate {} needs a person", gates.join(", "))
    };
    st.stopped = Some(json!({
        "by": "policy",
        "moment": "person-needed",
        "question": q.id,
        "gates": gates,
        "reason": format!("Question {}: {gate_text}, and humanGates.onPersonNeeded is stop.", q.id),
    }));
    st.questions.clear();
    let _ = state::append_log(
        &state::run_dir(&repo.common_dir, &st.run),
        &json!({"ts":crate::engine::now_millis(),"event":"policy-stop","question":q.id,"stopped":st.stopped}),
    );
}

/// The reply to a request after the policy settled a question: step replies and
/// `status` are rebuilt from the settled state, with the policy notice.
pub(crate) fn settled_reply(
    op: &str,
    result: Result<Value, Refusal>,
    notice: Option<String>,
    status: impl FnOnce() -> Value,
    packet: impl FnOnce() -> Result<Value, Refusal>,
) -> Value {
    let mut reply = match result {
        Ok(_) if op == "status" => status(),
        Ok(_) if matches!(op, "next" | "done" | "answer") => {
            packet().unwrap_or_else(|refusal| refusal.to_json())
        }
        Ok(reply) => reply,
        Err(refusal) => refusal.to_json(),
    };
    if let Some(notice) = notice {
        let combined = reply["notice"]
            .as_str()
            .filter(|existing| !existing.is_empty())
            .map_or_else(|| notice.clone(), |existing| format!("{existing} {notice}"));
        reply["notice"] = json!(combined);
    }
    reply
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Answer;
    use crate::testutil::git;
    use std::process::Command;

    const PLAN_SPEC: &str = include_str!("../../adlc-ticket/tests/fixtures/specs/listed.md");
    const PLAN_TICKET: &str =
        include_str!("../../adlc-ticket/tests/fixtures/tickets/good/basic.json");

    /// Calls `done`, and commits the run folder and retries once when the core asks.
    fn plan_done(engine: &Engine, top: &std::path::Path, run: &str) -> Value {
        let done = json!({"op":"done","session":"plan"});
        let reply = engine.handle(&done);
        if reply["refusal"]["code"] != "uncommitted-changes" {
            return reply;
        }
        let folder = format!(".adlc/changes/{run}");
        git(top, &["add", "--", &folder]).unwrap();
        git(top, &["commit", "-q", "-m", "Plan files", "--", &folder]).unwrap();
        engine.handle(&done)
    }

    /// A run at plan approval, with an `unclear-request` plan that waits for a person:
    /// the base's policy keeps that gate with a person. The planner question was settled
    /// by the rules.
    fn plan_waits_for_a_person(label: &str) -> (crate::testutil::Scratch, Repo, Engine, String) {
        let top = crate::testutil::temp_repo(label);
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"signing":{"mode":"unsigned"},"test":{"command":"git status --short"},
                "humanGates":{"level":"standard","gates":{"planApproval.unclear-request":"person"}}})
            .to_string(),
        )
        .unwrap();
        git(&top, &["add", "--", ".adlc/config.json"]).unwrap();
        git(&top, &["commit", "-q", "-m", "Base"]).unwrap();
        let engine = Engine::new(top.to_path_buf(), crate::steps::planning());
        let started =
            engine.handle(&json!({"op":"start","session":"plan","request":"Export rows as text"}));
        assert_eq!(started["ok"], true, "{started}");
        let run = started["run"].as_str().unwrap().to_string();
        let folder = top.join(format!(".adlc/changes/{run}"));
        std::fs::create_dir_all(&folder).unwrap();
        let mut ticket: Value = serde_json::from_str(PLAN_TICKET).unwrap();
        ticket["id"] = json!(run);
        ticket["decisions"] = json!([]);
        ticket["signals"] =
            json!([{"id":"unclear-request","from":"request","reason":"Synthetic signal"}]);
        std::fs::write(folder.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(folder.join("spec.md"), PLAN_SPEC).unwrap();
        std::fs::write(
            folder.join("questions.json"),
            r#"[{"id":"D1","text":"Which format?","options":[],"recommended":"CSV","reason":"Keeps rows portable."}]"#,
        )
        .unwrap();
        let asked = plan_done(&engine, &top, &run);
        assert_eq!(asked["step"], "questions", "{asked}");
        let mut ticket: Value =
            serde_json::from_slice(&std::fs::read(folder.join("ticket.json")).unwrap()).unwrap();
        ticket["decisions"][0]["noChange"] = json!(true);
        std::fs::write(folder.join("ticket.json"), ticket.to_string()).unwrap();
        let linked = plan_done(&engine, &top, &run);
        assert_eq!(linked["step"], "plan-approval", "{linked}");
        assert_eq!(linked["waitingFor"], "owner", "{linked}");
        let repo = crate::git::discover(&top).unwrap();
        (top, repo, engine, run)
    }

    /// The plan-approval statements of the run, by actor.
    fn approval_actors(repo: &Repo, run: &str) -> Vec<String> {
        adlc_evidence::read_chain(&repo.top, run)
            .unwrap()
            .into_iter()
            .filter(|(_, bytes)| {
                serde_json::from_slice::<Value>(bytes).unwrap()["predicate"]["step"]
                    == "plan-approval"
            })
            .map(|(commit, _)| adlc_evidence::actor(&repo.top, &commit).unwrap())
            .collect()
    }

    #[test]
    fn the_policy_cannot_approve_while_a_planner_question_has_no_answer() {
        let (_top, repo, engine, run) = plan_waits_for_a_person("policy-unanswered-question");
        let mut st = state::load(&repo.common_dir, &run).unwrap();
        // The rules may now settle the gate.
        let mut policy = Policy::of_run(&repo, &st).unwrap();
        for row in &mut policy.table.gates {
            if row.gate == "planApproval.unclear-request" {
                row.value = adlc_signals::gates::GateValue::Policy;
            }
        }
        let table = crate::steps::planning();
        assert!(
            crate::approve::policy_approvable(&repo, &st, &table, &policy)
                .unwrap()
                .is_some()
        );
        // A planner question without an answer appears after the approval request.
        let questions = repo.top.join(format!(".adlc/changes/{run}/questions.json"));
        let shown = std::fs::read_to_string(&questions).unwrap();
        std::fs::write(
            &questions,
            r#"[{"id":"D1","text":"Which format?","options":[],"recommended":"CSV","reason":"Keeps rows portable."},{"id":"D2","text":"Add a header row?","options":["Yes","No"],"recommended":"Yes","reason":"Names the columns."}]"#,
        )
        .unwrap();
        assert!(
            crate::approve::policy_approvable(&repo, &st, &table, &policy)
                .unwrap()
                .is_none()
        );
        let mut settler = PolicySettler {
            engine: &engine,
            policy: &policy,
            deadline: None,
            provider: None,
            approver: adlc_evidence::Approver::Rules,
            pending: Vec::new(),
            unrecorded: None,
            floor: None,
            intent: false,
            signed: false,
        };
        engine.settle(&repo, &mut st, &mut settler);
        assert!(approval_actors(&repo, &run).is_empty());
        assert!(
            !st.answers
                .iter()
                .any(|a| a.question.starts_with("approval-")),
            "{:?}",
            st.answers
        );
        // Without the question, the policy may approve the same plan.
        std::fs::write(&questions, shown).unwrap();
        assert!(
            crate::approve::policy_approvable(&repo, &st, &table, &policy)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_policy_approval_whose_later_write_fails_keeps_its_answer() {
        let (_top, repo, engine, run) = plan_waits_for_a_person("policy-approval-io");
        let mut st = state::load(&repo.common_dir, &run).unwrap();
        let question = st.questions[0].clone();
        assert!(question.id.starts_with("approval-"), "{question:?}");
        // The rules may now settle the gate.
        let mut policy = Policy::of_run(&repo, &st).unwrap();
        for row in &mut policy.table.gates {
            if row.gate == "planApproval.unclear-request" {
                row.value = adlc_signals::gates::GateValue::Policy;
            }
        }
        // The approval phase file cannot be written: the write after the statement fails.
        let dir = state::run_dir(&repo.common_dir, &run);
        let phase = dir.join("current-approval.json");
        std::fs::remove_file(&phase).unwrap();
        std::fs::create_dir(&phase).unwrap();
        let mut settler = PolicySettler {
            engine: &engine,
            policy: &policy,
            deadline: None,
            provider: None,
            approver: adlc_evidence::Approver::Rules,
            pending: Vec::new(),
            unrecorded: None,
            floor: None,
            intent: false,
            signed: false,
        };
        engine.settle(&repo, &mut st, &mut settler);
        // The statement is in the chain, so the policy answer stays and the reply names
        // the failed write.
        assert_eq!(approval_actors(&repo, &run), ["policy"]);
        assert!(
            st.answers
                .iter()
                .any(|a| a.question == question.id && a.by == AnswerBy::Policy),
            "{:?}",
            st.answers
        );
        assert!(st.questions.is_empty(), "{:?}", st.questions);
        assert_eq!(
            settler.unrecorded.as_ref().map(|refusal| refusal.code),
            Some("state-io")
        );
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        assert!(log.contains("\"event\":\"policy-incomplete\""), "{log}");
        assert!(!log.contains("\"event\":\"policy-skipped\""), "{log}");
        // The decision was logged before the statement, so the record names its gate.
        let decided = decisions(&repo, &st);
        assert!(
            decided
                .iter()
                .any(|decision| decision["question"] == question.id.as_str()
                    && decision["gate"] == "planApproval.unclear-request"),
            "{decided:?}"
        );
        // The file is writable again: the next done moves past plan approval on the one
        // policy statement.
        std::fs::remove_dir(&phase).unwrap();
        state::save_atomic(&dir, &st).unwrap();
        let next = plan_done(&engine, &repo.top, &run);
        assert_ne!(next["step"], "plan-approval", "{next}");
        assert_eq!(approval_actors(&repo, &run), ["policy"]);
    }

    #[test]
    fn a_policy_decision_that_failed_before_its_statement_voids_its_line() {
        let (_top, repo, mut st) = run("voided-decision", json!({}));
        let dir = state::run_dir(&repo.common_dir, &st.run);
        for event in [
            json!({"ts":10,"event":"policy-decision","gate":"planApproval.unclear-request","question":"approval-0123456789ab","answer":"approve","by":"policy","approver":"model","grant":"grant-0123456789ab"}),
            json!({"ts":11,"event":"policy-skipped","question":"approval-0123456789ab","code":"evidence","message":"Synthetic failure.","void":true}),
            json!({"ts":20,"event":"policy-decision","gate":"planApproval.unclear-request","question":"approval-0123456789ab","answer":"approve","by":"policy","approver":"rules"}),
        ] {
            state::append_log(&dir, &event).unwrap();
        }
        st.answers = vec![answer(
            "approval-0123456789ab",
            "approve",
            AnswerBy::Policy,
            20,
        )];
        let decided = decisions(&repo, &st);
        assert_eq!(decided.len(), 1, "{decided:?}");
        assert_eq!(decided[0]["approver"], "rules", "{decided:?}");
        assert!(decided[0].get("grant").is_none(), "{decided:?}");
    }

    /// Settles the first open question as a successful policy decision that leaves
    /// `intent` and `signed` as the real decision would, then gives the policy answer
    /// `text` to each later question through the shared loop and `PolicySettler`.
    struct AfterDecision<'a> {
        inner: PolicySettler<'a>,
        first: String,
        signed: bool,
    }

    impl Settler for AfterDecision<'_> {
        fn by(&self) -> AnswerBy {
            self.inner.by()
        }
        fn turn(&mut self) {
            self.inner.turn();
        }
        fn choose(&mut self, _repo: &Repo, _st: &RunState, q: &Question) -> Choice {
            if q.id == self.first {
                Choice::Approve
            } else {
                Choice::Answer {
                    policy: "rules",
                    text: "Use the synthetic default.".into(),
                    cause: None,
                }
            }
        }
        fn approve(
            &mut self,
            _repo: &Repo,
            st: &mut RunState,
            q: &Question,
        ) -> Result<(), Refusal> {
            st.questions.retain(|open| open.id != q.id);
            self.inner.intent = true;
            self.inner.signed = self.signed;
            Ok(())
        }
        fn answered(
            &mut self,
            repo: &Repo,
            st: &mut RunState,
            q: &Question,
            policy: &str,
            text: &str,
            cause: Option<&'static str>,
        ) -> Result<(), Refusal> {
            self.inner.answered(repo, st, q, policy, text, cause)
        }
        fn stop(
            &mut self,
            repo: &Repo,
            st: &mut RunState,
            q: &Question,
            policy: &str,
            reason: &str,
        ) {
            self.inner.stop(repo, st, q, policy, reason);
        }
        fn fail(
            &mut self,
            repo: &Repo,
            st: &mut RunState,
            q: &Question,
            before: RunState,
            refusal: Refusal,
        ) -> Failure {
            self.inner.fail(repo, st, q, before, refusal)
        }
        fn limit(&mut self, repo: &Repo, st: &mut RunState, q: &Question) {
            self.inner.limit(repo, st, q);
        }
    }

    /// Runs a settlement of a decided question, then of a planner question whose
    /// answer cannot be recorded. Returns the run, its state and its log after it.
    fn decision_then_failed_answer(
        label: &str,
        signed: bool,
        log: &[Value],
    ) -> (crate::testutil::Scratch, Repo, RunState, String) {
        let (top, repo, mut st) = run(
            label,
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"standard"}}),
        );
        let engine = Engine::new(top.to_path_buf(), crate::steps::stubs());
        let dir = state::run_dir(&repo.common_dir, &st.run);
        for event in log {
            state::append_log(&dir, event).unwrap();
        }
        let question = |id: &str| Question {
            id: id.into(),
            text: "A synthetic question.".into(),
            options: vec![],
            recommended: None,
            reason: None,
        };
        st.questions = vec![question("decided"), question("D1")];
        st.waiting_for = state::WaitingFor::Owner;
        // The answer to D1 writes the decisions file. A folder in its place fails that
        // write after the question left the open list.
        st.existing_work = Some(json!({"intent":{"source":"none"}}));
        std::fs::create_dir(dir.join("decisions.json")).unwrap();
        let policy = Policy::of_run(&repo, &st).unwrap();
        let mut settler = AfterDecision {
            inner: PolicySettler {
                engine: &engine,
                policy: &policy,
                deadline: None,
                provider: None,
                approver: adlc_evidence::Approver::Rules,
                pending: Vec::new(),
                unrecorded: None,
                floor: None,
                intent: false,
                signed: false,
            },
            first: "decided".into(),
            signed,
        };
        engine.settle(&repo, &mut st, &mut settler);
        assert!(
            settler.inner.unrecorded.is_none(),
            "{:?}",
            settler.inner.unrecorded
        );
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        drop(settler);
        drop(engine);
        (top, repo, st, log)
    }

    fn skipped(log: &str, question: &str) -> Vec<Value> {
        log.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|event| event["event"] == "policy-skipped" && event["question"] == question)
            .collect()
    }

    #[test]
    fn a_failed_answer_after_a_signed_decision_restores_its_question() {
        let (_top, _repo, st, log) = decision_then_failed_answer("failed-after-signed", true, &[]);
        assert_eq!(
            st.questions
                .iter()
                .map(|q| q.id.as_str())
                .collect::<Vec<_>>(),
            ["D1"]
        );
        assert!(
            st.answers.iter().all(|a| a.question != "D1"),
            "{:?}",
            st.answers
        );
        assert!(!log.contains("\"event\":\"policy-incomplete\""), "{log}");
        let skipped = skipped(&log, "D1");
        assert_eq!(skipped.len(), 1, "{log}");
        assert!(skipped[0].get("void").is_none(), "{log}");
    }

    #[test]
    fn a_failed_answer_after_a_logged_decision_keeps_an_earlier_line() {
        let earlier = json!({"ts":10,"event":"policy-decision","gate":QUESTIONS,"question":"D1","answer":"Use the synthetic default.","by":"policy","approver":"rules"});
        let (_top, repo, mut st, log) =
            decision_then_failed_answer("failed-after-logged", false, &[earlier]);
        let skipped = skipped(&log, "D1");
        assert_eq!(skipped.len(), 1, "{log}");
        assert!(skipped[0].get("void").is_none(), "{log}");
        // The earlier policy answer to D1 still finds its decision line and its gate.
        st.answers.push(answer(
            "D1",
            "Use the synthetic default.",
            AnswerBy::Policy,
            10,
        ));
        let decided = decisions(&repo, &st);
        assert_eq!(decided.len(), 1, "{decided:?}");
        assert_eq!(decided[0]["gate"], QUESTIONS, "{decided:?}");
    }

    /// A started run whose base commit holds `config` as `.adlc/config.json`.
    fn run(label: &str, config: Value) -> (crate::testutil::Scratch, Repo, RunState) {
        let top = crate::testutil::temp_repo(label);
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(top.join(".adlc/config.json"), config.to_string()).unwrap();
        git(&top, &["add", "--", ".adlc/config.json"]).unwrap();
        git(&top, &["commit", "-q", "-m", "Base"]).unwrap();
        let engine = Engine::new(top.to_path_buf(), crate::steps::stubs());
        let started =
            engine.handle(&json!({"op":"start","session":"record","request":"Synthetic change"}));
        assert_eq!(started["ok"], true, "{started}");
        let repo = crate::git::discover(&top).unwrap();
        let st = state::load(&repo.common_dir, started["run"].as_str().unwrap()).unwrap();
        (top, repo, st)
    }

    fn answer(question: &str, text: &str, by: AnswerBy, at: u64) -> Answer {
        Answer {
            question: question.into(),
            text: text.into(),
            reply: None,
            by,
            at,
        }
    }

    #[test]
    fn the_policy_refreezes_only_test_files_from_the_run_base() {
        let (top, repo, st) = run("refreeze-base-tests", json!({}));
        // A file at the run base qualifies; a file that the change added does not.
        assert!(refreezes_base_tests(
            &repo,
            &st,
            &json!({"files":[".adlc/config.json"]})
        ));
        std::fs::create_dir_all(top.join("tests")).unwrap();
        std::fs::write(top.join("tests/added.rs"), "// synthetic\n").unwrap();
        git(&top, &["add", "--", "tests/added.rs"]).unwrap();
        git(&top, &["commit", "-q", "-m", "Added test"]).unwrap();
        for files in [
            json!(["tests/added.rs"]),
            json!([".adlc/config.json", "tests/added.rs"]),
            json!([]),
        ] {
            assert!(
                !refreezes_base_tests(&repo, &st, &json!({ "files": files })),
                "{files}"
            );
        }
        // An accept without an unlock names no files: the owner decides.
        assert!(!refreezes_base_tests(&repo, &st, &json!({})));
    }

    #[test]
    fn repeated_policy_decisions_keep_their_own_reasons() {
        let (_top, repo, mut st) = run("repeated-decisions", json!({}));
        let dir = state::run_dir(&repo.common_dir, &st.run);
        for (at, reason) in [(10, "First fixture."), (20, "Second fixture.")] {
            st.answers.push(answer(
                adlc_signals::gates::REFREEZE_UNLOCK,
                "unlock",
                AnswerBy::Policy,
                at,
            ));
            state::append_log(
                &dir,
                &json!({"ts":at,"event":"policy-decision","gate":"refreeze","question":"refreeze-unlock","answer":"unlock","by":"policy","approver":"model","grant":"grant-0123456789ab","reason":reason}),
            )
            .unwrap();
        }
        let reasons: Vec<Value> = decisions(&repo, &st)
            .iter()
            .map(|decision| decision["reason"].clone())
            .collect();
        assert_eq!(reasons, [json!("First fixture."), json!("Second fixture.")]);
    }

    #[test]
    fn decided_without_you_marks_away_answers_as_a_person() {
        let top = crate::testutil::temp_repo("decided-without-you");
        std::fs::write(top.join("README.md"), "Synthetic\n").unwrap();
        for args in [
            &["add", "--", "README.md"][..],
            &["commit", "-q", "-m", "Base"],
        ] {
            git(&top, args).unwrap();
        }
        let engine = Engine::new(top.to_path_buf(), crate::steps::stubs());
        let started = engine
            .handle(&json!({"op":"start","session":"without-you","request":"Synthetic change"}));
        assert_eq!(started["ok"], true, "{started}");
        let repo = crate::git::discover(&top).unwrap();
        let mut st = state::load(&repo.common_dir, started["run"].as_str().unwrap()).unwrap();
        st.answers = vec![answer("D1", "Keep", AnswerBy::Away, 10)];
        // Without a policy decision there is no block, so the reply keeps its bytes.
        assert_eq!(without_you(&repo, &st), None);
        st.answers.push(answer("D2", "CSV", AnswerBy::Policy, 20));
        st.answers.push(answer("D3", "Short", AnswerBy::Owner, 30));
        state::append_log(
            &state::run_dir(&repo.common_dir, &st.run),
            &json!({"ts":20,"event":"policy-decision","gate":QUESTIONS,"question":"D2","answer":"CSV","by":"policy","approver":APPROVER}),
        )
        .unwrap();
        assert_eq!(
            without_you(&repo, &st).as_deref(),
            Some("D1 (questions, person (away)): Keep; D2 (questions, policy): CSV")
        );
    }

    fn log(repo: &Repo, st: &RunState, question: &str, gate: &str) {
        state::append_log(
            &state::run_dir(&repo.common_dir, &st.run),
            &json!({"ts":1,"event":"policy-decision","gate":gate,"question":question,"answer":"x","by":"policy","approver":APPROVER}),
        )
        .unwrap();
    }

    #[test]
    fn the_record_counts_deciders_and_lists_each_policy_gate() {
        let (_top, repo, mut st) = run(
            "gate-record",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"standard"}}),
        );
        st.answers = vec![
            answer("D1", "CSV", AnswerBy::Policy, 10),
            answer("D2", "Short", AnswerBy::Owner, 20),
            answer("D3", "Keep", AnswerBy::Away, 25),
            answer("approval-0123456789ab", "approve", AnswerBy::Policy, 30),
            answer("handover-build", "retry", AnswerBy::Policy, 40),
        ];
        log(&repo, &st, "D1", QUESTIONS);
        log(
            &repo,
            &st,
            "approval-0123456789ab",
            "planApproval.unclear-request, planApproval.sensitive-code",
        );
        log(&repo, &st, "handover-build", HANDOVER);
        let record = record(&repo, &st).unwrap();
        assert_eq!(
            serde_json::to_value(&record).unwrap(),
            json!({
                "schema":"adlc.gate-record/1",
                "counts":{"person":2,"policy":3},
                "decisions":[
                    {"gate":"questions","question":"D1","answer":"CSV","approver":"rules"},
                    {"gate":"planApproval.unclear-request","question":"approval-0123456789ab","answer":"approve","approver":"rules"},
                    {"gate":"planApproval.sensitive-code","question":"approval-0123456789ab","answer":"approve","approver":"rules"},
                    {"gate":"handover","question":"handover-build","answer":"retry","approver":"rules"}
                ]
            })
        );
    }

    #[test]
    fn a_section_at_the_base_records_even_without_a_policy_decision() {
        let (_top, repo, mut st) = run(
            "gate-record-person",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"strict"}}),
        );
        st.answers = vec![answer("D1", "CSV", AnswerBy::Owner, 10)];
        let record = record(&repo, &st).unwrap();
        assert_eq!(record.counts.person, 1);
        assert_eq!(record.counts.policy, 0);
        assert!(record.decisions.is_empty());
    }

    #[test]
    fn a_proxy_answer_counts_apart_and_never_as_a_person() {
        let (_top, repo, mut st) = run(
            "gate-record-proxy",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"proxyAnswers":"allowed"}}),
        );
        st.answers = vec![
            answer("D1", "CSV", AnswerBy::Proxy, 10),
            answer("D2", "Keep", AnswerBy::Owner, 20),
        ];
        let record = record(&repo, &st).unwrap();
        assert_eq!(record.counts.person, 1);
        assert_eq!(record.counts.proxy, 1);
        assert_eq!(
            serde_json::to_value(record.counts).unwrap(),
            json!({"person":1,"policy":0,"proxy":1})
        );
        assert!(without_you(&repo, &st).is_none());
    }

    /// A grant key made at run time, outside the repository: its private key path and
    /// its public key line. `None` without ssh-keygen.
    fn grant_key(dir: &std::path::Path) -> Option<(std::path::PathBuf, String)> {
        let key = dir.join("grant_key");
        let made = adlc_conformance::test_env::ssh_keygen(
            "the grant tests",
            Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "synthetic", "-f"])
                .arg(&key),
        )?;
        assert!(made.status.success(), "{made:?}");
        let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
        Some((key, public.trim().to_string()))
    }

    /// Writes `grant` as a grant file in `dir` and signs it with `key`. Returns its path.
    fn signed_grant(
        dir: &std::path::Path,
        key: &std::path::Path,
        grant: &Value,
    ) -> std::path::PathBuf {
        let path = dir.join("grant.json");
        std::fs::write(&path, grant.to_string()).unwrap();
        let _ = std::fs::remove_file(dir.join("grant.json.sig"));
        let signed = Command::new("ssh-keygen")
            .args([
                "-q",
                "-Y",
                "sign",
                "-n",
                adlc_evidence::GRANT_NAMESPACE,
                "-f",
            ])
            .arg(key)
            .arg(&path)
            .status()
            .unwrap();
        assert!(signed.success());
        path
    }

    fn grant_body(scope: &[&str]) -> Value {
        json!({"schema":"adlc.grant/1","repository":"acme/app","scope":scope,"expires":"2999-01-01T00:00:00Z"})
    }

    /// A run whose base lists `public` as a grant key at level autonomous, with origin on
    /// a synthetic GitHub repository.
    fn granted_run(label: &str, public: &str) -> (crate::testutil::Scratch, Repo, RunState) {
        let (top, repo, st) = run(
            label,
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous","grantKeys":[public]}}),
        );
        git(
            &top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        (top, repo, st)
    }

    #[test]
    fn a_bound_grant_opens_the_grant_gates_that_it_names() {
        let keys = crate::testutil::temp_dir("grant-keys");
        let Some((key, public)) = grant_key(&keys) else {
            return;
        };
        let (_top, repo, mut st) = granted_run("grant-opens", &public);
        // Without a grant, a `grant` gate needs a person.
        let policy = Policy::of_run(&repo, &st).unwrap();
        assert_eq!(policy.settles("planApproval.sensitive-code"), None);
        assert_eq!(policy.settles(QUESTIONS), Some(Settles::Rules));
        let path = signed_grant(&keys, &key, &grant_body(&["planApproval.sensitive-code"]));
        let launch = crate::grant::LaunchGrant::from_value(Some(path.as_os_str()))
            .unwrap()
            .unwrap();
        let id = crate::grant::bind(&repo, &st, &launch).unwrap();
        assert_eq!(id, launch.id());
        // `status` shows the grant from the start of the run.
        let engine = Engine::new(repo.top.clone(), crate::steps::stubs());
        let status = engine.handle(&json!({"op":"status","session":"record","run":st.run}));
        assert_eq!(
            status["grant"],
            json!({"id":id,"scope":["planApproval.sensitive-code"],"expires":"2999-01-01T00:00:00Z","source":"launch"}),
            "{status}"
        );
        let policy = Policy::of_run(&repo, &st).unwrap();
        assert_eq!(
            policy.settles("planApproval.sensitive-code"),
            Some(Settles::Grant)
        );
        // The grant opens only the gates that it names.
        assert_eq!(policy.settles("planApproval.existing-work"), None);
        assert!(policy.allows_approval(&["planApproval.sensitive-code".into()]));
        assert!(!policy.allows_approval(&[
            "planApproval.sensitive-code".into(),
            "planApproval.existing-work".into()
        ]));
        assert_eq!(
            policy.grant_for(&["planApproval.sensitive-code".into()]),
            Some(id.as_str())
        );
        assert_eq!(policy.grant_for(&[QUESTIONS.into()]), None);
        // An expired grant opens nothing.
        assert!(crate::grant::held_at(&repo, &st, "3000-01-01T00:00:00Z").is_none());
        // The record counts the grant's decision apart and names the grant.
        st.answers = vec![
            answer("D1", "CSV", AnswerBy::Policy, 10),
            answer("approval-0123456789ab", "approve", AnswerBy::Policy, 20),
        ];
        log(&repo, &st, "D1", QUESTIONS);
        state::append_log(
            &state::run_dir(&repo.common_dir, &st.run),
            &json!({"ts":2,"event":"policy-decision","gate":"planApproval.sensitive-code","question":"approval-0123456789ab","answer":"approve","by":"policy","approver":APPROVER,"grant":id}),
        )
        .unwrap();
        let record = record(&repo, &st).unwrap();
        assert_eq!(
            serde_json::to_value(&record).unwrap(),
            json!({
                "schema":"adlc.gate-record/1",
                "counts":{"person":0,"policy":1,"grant":1},
                "decisions":[
                    {"gate":"questions","question":"D1","answer":"CSV","approver":"rules"},
                    {"gate":"planApproval.sensitive-code","question":"approval-0123456789ab","answer":"approve","approver":"rules","grant":id}
                ]
            })
        );
        assert_eq!(
            summary(&repo, &st).as_deref(),
            Some(format!("D1 (questions): CSV; approval-0123456789ab (planApproval.sensitive-code, grant {id}): approve").as_str())
        );
        let evidence = crate::grant::evidence(&repo, &st).unwrap();
        assert_eq!(evidence.len(), 1);
        assert_eq!(evidence[0].name, "run-grant");
    }

    /// The budgets that a policy re-freeze of `.adlc/config.json` announces in `st`.
    fn refreeze_budgets(repo: &Repo, st: &RunState) -> Vec<std::time::Duration> {
        let mut budgets = Vec::new();
        let reply = adlc_models::stub::without_provider_env(|| {
            refreeze(
                repo,
                st,
                &json!({"files":[".adlc/config.json"]}),
                "The fixture did not run.",
                None,
                "Unlock the synthetic test.",
                &mut |budget| match budget {
                    crate::engine::ReplyBudget::Work(limit) => budgets.push(limit),
                    _ => panic!("unexpected frame"),
                },
            )
        });
        // Without a provider the model approver does not approve: the owner decides.
        assert!(reply.unwrap().is_none());
        budgets
    }

    #[test]
    fn a_refreeze_that_the_model_approver_may_decide_announces_its_budget() {
        let keys = crate::testutil::temp_dir("refreeze-budget-keys");
        let Some((key, public)) = grant_key(&keys) else {
            return;
        };
        let (_top, repo, st) = run(
            "refreeze-budget",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous","grantKeys":[public],"gates":{"refreeze":"grant"}}}),
        );
        git(
            &repo.top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        // The run's signal file, which the policy reads before a decision after the plan.
        std::fs::write(
            state::run_dir(&repo.common_dir, &st.run).join("signals.json"),
            json!({"base":null,"signals":[],"steps":["build"],"notRun":[],"reviewers":[],"size":"standard"})
                .to_string(),
        )
        .unwrap();
        // Without a grant that opens `refreeze`, the owner decides: no budget.
        assert!(refreeze_budgets(&repo, &st).is_empty());
        let path = signed_grant(&keys, &key, &grant_body(&["refreeze"]));
        let launch = crate::grant::LaunchGrant::from_value(Some(path.as_os_str()))
            .unwrap()
            .unwrap();
        crate::grant::bind(&repo, &st, &launch).unwrap();
        // With it, one work frame covers the model approver's deadline.
        let budgets = refreeze_budgets(&repo, &st);
        assert_eq!(budgets, [REFREEZE_REPLY_LIMIT], "{budgets:?}");
        assert!(REFREEZE_REPLY_LIMIT > crate::eval::OWNER_SETTLE_LIMIT);
    }

    #[test]
    fn a_plan_entry_meets_a_glob_when_their_paths_may_meet() {
        for (pattern, planned, meets) in [
            ("src/**", "src/lib.rs", true),
            ("src/**", "src", true),
            ("src/**", "src/", true),
            ("src/**", "src/export/**", true),
            ("src/export/**", "src/**", true),
            ("src/**", "docs/**", false),
            ("src/**", "docs/guide.md", false),
            ("src/*.rs", "src/lib.rs", true),
            ("src/*.rs", "srcs/lib.rs", false),
            // A wildcard at the start meets every glob entry: any doubt is a match.
            ("**/*.rs", "docs/**", true),
            ("ci/deploy.yml", "ci", true),
            ("ci/deploy.yml", "ci/build.yml", false),
            // A folder entry counts as `<folder>/**`: a wildcard at the start of the cap
            // may meet a path in it.
            ("**/*.yml", "ci", true),
            ("**/deploy/**", "services", true),
            ("*/keys/**", "config", true),
            ("src/**", "docs", false),
            ("src", "srcs", false),
            // `.` is the whole repository.
            ("src/**", ".", true),
            ("**/*.yml", ".", true),
            ("**/*.yml", "./", true),
        ] {
            assert_eq!(may_overlap(pattern, planned), meets, "{pattern} {planned}");
        }
    }

    const SENSITIVE: &str = "planApproval.sensitive-code";

    /// A policy at level standard with max autonomous, whose `paths` entry caps
    /// `deploy/**` at person, under a standing grant with personal level autonomous that
    /// names the sensitive-code plan approval and `refreeze`.
    fn deploy_policy(planned: &[&str], changed: &[&str], refreeze: &str) -> Policy {
        let section = adlc_signals::gates::HumanGates::from_config(&json!({"humanGates":{
            "level":"standard","max":"autonomous","gates":{"refreeze":"grant"},
            "paths":[
                {"paths":["deploy/**"],"gate":"person"},
                {"paths":["tests/**"],"gate":refreeze}
            ]
        }}))
        .unwrap()
        .unwrap();
        Policy {
            table: adlc_signals::gates::effective(Some(&section), None),
            changed: changed.iter().map(|path| path.to_string()).collect(),
            planned: planned.iter().map(|path| path.to_string()).collect(),
            diff_signals: Vec::new(),
            grant: Some(crate::grant::Held {
                id: "grant-synthetic".into(),
                grant: adlc_signals::grants::Grant {
                    repository: "acme/app".into(),
                    scope: vec![SENSITIVE.into(), "refreeze".into()],
                    expires: "2999-01-01T00:00:00Z".into(),
                    issued: None,
                    request: None,
                    personal_level: Some(adlc_signals::gates::Level::Autonomous),
                },
            }),
        }
    }

    #[test]
    fn a_cap_below_a_gate_that_a_personal_level_raised_keeps_the_plan_with_a_person() {
        // The grant raises the gate from person to grant and opens it.
        let open = deploy_policy(&["docs"], &[], "grant");
        assert_eq!(open.settles(SENSITIVE), Some(Settles::Grant));
        // A plan that names the capped folder needs a person, as a path, a folder or a glob.
        for planned in ["deploy/app.yml", "deploy", "deploy/**", "."] {
            let policy = deploy_policy(&[planned], &[], "grant");
            assert_eq!(policy.planned_cap(SENSITIVE), Some(GateValue::Person));
            assert_eq!(policy.settles(SENSITIVE), None, "{planned}");
        }
    }

    #[test]
    fn a_plan_approval_under_a_raised_gate_lapses_when_the_run_changes_a_capped_path() {
        let gates = [SENSITIVE.to_string()];
        assert_eq!(
            deploy_policy(&["docs"], &["docs/guide.md"], "grant").approval_lapse(&gates),
            None
        );
        let reason = deploy_policy(&["docs"], &["docs/guide.md", "deploy/app.yml"], "grant")
            .approval_lapse(&gates)
            .unwrap();
        assert!(reason.contains("approved the plan"), "{reason}");
        assert!(
            reason.contains(&format!("caps `{SENSITIVE}` at `person`")),
            "{reason}"
        );
        assert!(reason.contains("`deploy/app.yml`"), "{reason}");
    }

    #[test]
    fn a_refreeze_by_the_policy_lapses_when_the_run_changes_a_path_capped_below_grant() {
        assert_eq!(
            deploy_policy(&["docs"], &["docs/guide.md"], "grant").decision_lapse("refreeze"),
            None
        );
        let reason = deploy_policy(&["docs"], &["deploy/app.yml"], "grant")
            .decision_lapse("refreeze")
            .unwrap();
        assert!(
            reason.contains("decided `refreeze` after the plan"),
            "{reason}"
        );
        assert!(reason.contains("`deploy/app.yml`"), "{reason}");
        // A cap at grant still lets the grant decide; a cap at person does not.
        assert_eq!(
            deploy_policy(&["docs"], &["tests/a_test.rs"], "grant").decision_lapse("refreeze"),
            None
        );
        let reason = deploy_policy(&["docs"], &["tests/a_test.rs"], "person")
            .decision_lapse("refreeze")
            .unwrap();
        assert!(reason.contains("`tests/a_test.rs`"), "{reason}");
    }

    #[test]
    fn a_floor_path_or_cap_that_the_plan_names_keeps_decisions_with_a_person() {
        let keys = crate::testutil::temp_dir("planned-floor-keys");
        let Some((key, public)) = grant_key(&keys) else {
            return;
        };
        let (_top, repo, st) = run(
            "planned-floor",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous","grantKeys":[public],
                "gates":{"refreeze":"grant"},"floorPaths":["ci/**"],
                "paths":[{"paths":["deploy/**"],"gate":"person"}]}}),
        );
        git(
            &repo.top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        std::fs::write(
            state::run_dir(&repo.common_dir, &st.run).join("signals.json"),
            json!({"base":null,"signals":[],"steps":["build"],"notRun":[],"reviewers":[],"size":"standard"})
                .to_string(),
        )
        .unwrap();
        let path = signed_grant(&keys, &key, &grant_body(&["refreeze"]));
        let launch = crate::grant::LaunchGrant::from_value(Some(path.as_os_str()))
            .unwrap()
            .unwrap();
        crate::grant::bind(&repo, &st, &launch).unwrap();
        let mut policy = Policy::of_run(&repo, &st).unwrap();
        let decide = |policy: &Policy| {
            policy.settles_decision(
                &repo,
                &st,
                adlc_signals::gates::REFREEZE,
                adlc_signals::gates::REFREEZE_UNLOCK,
                "unlock",
            )
        };
        for (planned, settles) in [
            (vec!["docs/**"], Some(Settles::Grant)),
            (vec!["ci/build.yml"], None),
            (vec!["ci"], None),
            (vec![".adlc/config.json"], None),
            (vec!["deploy/run.sh"], None),
            // The run's own folder is not a floor path.
            (
                vec![format!(".adlc/changes/{}/spec.md", st.run).leak() as &str],
                Some(Settles::Grant),
            ),
            // Without a change list, any cap holds: a person decides.
            (vec![], None),
        ] {
            policy.planned = planned.iter().map(|path| path.to_string()).collect();
            assert_eq!(decide(&policy), settles, "{planned:?}");
        }
    }

    #[test]
    fn a_grant_by_an_unlisted_key_or_for_another_repository_does_not_bind() {
        let keys = crate::testutil::temp_dir("grant-unlisted-keys");
        let Some((key, _)) = grant_key(&keys) else {
            return;
        };
        let listed = crate::testutil::temp_dir("grant-listed-keys");
        let Some((listed_key, public)) = grant_key(&listed) else {
            return;
        };
        let (_top, repo, st) = granted_run("grant-unlisted", &public);
        let path = signed_grant(&keys, &key, &grant_body(&["planApproval.sensitive-code"]));
        let launch = crate::grant::LaunchGrant::from_value(Some(path.as_os_str()))
            .unwrap()
            .unwrap();
        let refusal = crate::grant::bind(&repo, &st, &launch).unwrap_err();
        assert_eq!(refusal.code, "grant");
        assert!(refusal.message.contains("grantKeys"), "{}", refusal.message);
        assert!(crate::grant::record(&repo, &st).is_none());
        let mut other = grant_body(&["planApproval.sensitive-code"]);
        other["repository"] = json!("acme/other");
        let path = signed_grant(&listed, &listed_key, &other);
        let launch = crate::grant::LaunchGrant::from_value(Some(path.as_os_str()))
            .unwrap()
            .unwrap();
        let refusal = crate::grant::bind(&repo, &st, &launch).unwrap_err();
        assert!(
            refusal.message.contains("acme/other"),
            "{}",
            refusal.message
        );
    }

    #[test]
    fn a_launch_grant_set_after_start_does_not_reach_the_run() {
        let keys = crate::testutil::temp_dir("grant-late-keys");
        let Some((key, public)) = grant_key(&keys) else {
            return;
        };
        let (_top, repo, st) = granted_run("grant-late", &public);
        let path = signed_grant(&keys, &key, &grant_body(&["planApproval.sensitive-code"]));
        let launch = crate::grant::LaunchGrant::from_value(Some(path.as_os_str())).unwrap();
        // A later process holds a valid grant, but only `start` binds one.
        let engine = Engine::new(repo.top.clone(), crate::steps::stubs()).with_grant(launch);
        for op in ["status", "next"] {
            engine.handle(&json!({"op":op,"session":"record","run":st.run}));
        }
        assert!(crate::grant::record(&repo, &st).is_none());
        let status = engine.handle(&json!({"op":"status","session":"record","run":st.run}));
        assert!(status.get("grant").is_none(), "{status}");
        let policy = Policy::of_run(&repo, &st).unwrap();
        assert_eq!(policy.settles("planApproval.sensitive-code"), None);
    }

    /// A terminal grant file as `adlc-next grant` writes it: issued a minute ago, for
    /// eight hours.
    fn terminal_body(scope: &[&str]) -> Value {
        let now = adlc_signals::remote::seconds(&adlc_evidence::timestamp()).unwrap();
        json!({"schema":"adlc.grant/1","repository":"acme/app","scope":scope,
            "issued":adlc_evidence::timestamp_at(now - 60),
            "expires":adlc_evidence::timestamp_at(now + 8 * 3600)})
    }

    /// Writes a terminal grant in the unsigned repository of `top` before origin exists,
    /// so nothing is pushed. Returns its id.
    fn terminal_grant(top: &std::path::Path, body: &Value, standing: bool) -> String {
        let bytes = body.to_string().into_bytes();
        let id = adlc_signals::grants::id(&bytes);
        adlc_evidence::write_grant(top, &id, &bytes, &adlc_evidence::Signer::Unsigned, standing)
            .unwrap();
        id
    }

    #[test]
    fn a_terminal_grant_binds_with_start_grant_and_opens_its_gates() {
        let (top, repo, st) = run(
            "grant-terminal",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous"}}),
        );
        let id = terminal_grant(
            &top,
            &terminal_body(&["planApproval.sensitive-code"]),
            false,
        );
        git(
            &top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        let reference = adlc_evidence::grant_ref(&id).unwrap();
        assert_eq!(
            crate::grant::bind_terminal(&repo, &st, &reference, "terminal").unwrap(),
            id
        );
        let record = crate::grant::record(&repo, &st).unwrap();
        assert!(record.commit.is_some());
        assert!(record.signature.is_empty());
        let policy = Policy::of_run(&repo, &st).unwrap();
        assert_eq!(
            policy.settles("planApproval.sensitive-code"),
            Some(Settles::Grant)
        );
        assert_eq!(policy.settles("planApproval.existing-work"), None);
        // A changed grant file no longer matches its commit, so it opens nothing.
        let mut tampered = record.clone();
        tampered.grant = grant_body(&["planApproval.existing-work"]).to_string();
        tampered.id = adlc_signals::grants::id(tampered.grant.as_bytes());
        std::fs::write(
            state::run_dir(&repo.common_dir, &st.run).join("grant.json"),
            serde_json::to_vec(&tampered).unwrap(),
        )
        .unwrap();
        assert!(crate::grant::held(&repo, &st).is_none());
    }

    #[test]
    fn a_missing_terminal_grant_refuses_the_start() {
        let (top, repo, st) = run(
            "grant-missing",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous"}}),
        );
        git(
            &top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        let reference = adlc_evidence::grant_ref("grant-0123456789ab").unwrap();
        let refusal = crate::grant::bind_terminal(&repo, &st, &reference, "terminal").unwrap_err();
        assert_eq!(refusal.code, "grant");
        assert!(
            refusal.message.contains("does not exist"),
            "{}",
            refusal.message
        );
    }

    #[test]
    fn a_personal_level_loosens_gates_only_through_a_standing_grant() {
        let (top, repo, st) = run(
            "grant-standing",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"strict"}}),
        );
        let scope = ["questions", "planApproval.sensitive-code"];
        // A one-off grant without a personal level opens nothing at level strict.
        let plain = terminal_grant(&top, &terminal_body(&scope), false);
        let mut standing = terminal_body(&scope);
        standing["personalLevel"] = json!("standard");
        terminal_grant(&top, &standing, true);
        git(
            &top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        let reference = adlc_evidence::grant_ref(&plain).unwrap();
        crate::grant::bind_terminal(&repo, &st, &reference, "terminal").unwrap();
        let policy = Policy::of_run(&repo, &st).unwrap();
        assert_eq!(policy.settles(QUESTIONS), None);
        // The standing grant carries the personal level: it raises the low-risk gate to
        // grant and opens it. The risky gate stays with a person at level standard.
        crate::grant::bind_terminal(&repo, &st, adlc_evidence::STANDING_GRANT_REF, "standing")
            .unwrap();
        let policy = Policy::of_run(&repo, &st).unwrap();
        assert_eq!(policy.settles(QUESTIONS), Some(Settles::Grant));
        assert_eq!(policy.settles("planApproval.sensitive-code"), None);
        // `status` shows that the standing grant applied, with its personal level.
        let status = crate::grant::status(&repo, &st).unwrap();
        assert_eq!(status["source"], "standing");
        assert_eq!(status["personalLevel"], "standard");
        let line = crate::grant::standing_line(&top).unwrap();
        assert!(line.starts_with("standing-grant: ok ("), "{line}");
    }

    /// A terminal grant lasts at most 30 days from its signed issue time, and holds only
    /// from that time. A grant from before grants carried an issue time is measured from
    /// the time of the check.
    #[test]
    fn a_terminal_grant_binds_only_within_30_days_and_from_its_issue_time() {
        let (top, repo, st) = run(
            "grant-terminal-length",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous"}}),
        );
        let scope = ["planApproval.sensitive-code"];
        let now = adlc_signals::remote::seconds(&adlc_evidence::timestamp()).unwrap();
        let day = 86_400;
        let body = |issued: Option<u64>, expires: u64| {
            let mut body = grant_body(&scope);
            body["expires"] = json!(adlc_evidence::timestamp_at(expires));
            if let Some(issued) = issued {
                body["issued"] = json!(adlc_evidence::timestamp_at(issued));
            }
            body
        };
        let cases = [
            (body(Some(now - day), now + 29 * day), None),
            (
                body(Some(now - day), now + 29 * day + 1),
                Some("more than 30 days"),
            ),
            (body(None, now + 29 * day), None),
            (body(None, now + 31 * day), Some("more than 30 days")),
            (grant_body(&scope), Some("more than 30 days")),
            (body(Some(now + 3600), now + 7200), Some("holds from")),
        ];
        let ids: Vec<String> = cases
            .iter()
            .map(|(body, _)| terminal_grant(&top, body, false))
            .collect();
        git(
            &top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        for ((body, needle), id) in cases.iter().zip(&ids) {
            let reference = adlc_evidence::grant_ref(id).unwrap();
            let bound = crate::grant::bind_terminal(&repo, &st, &reference, "terminal");
            match needle {
                None => assert_eq!(bound.as_ref().ok(), Some(id), "{body}"),
                Some(needle) => {
                    let refusal = bound.unwrap_err();
                    assert_eq!(refusal.code, "grant", "{body}");
                    assert!(
                        refusal.message.contains(needle),
                        "{body}: {}",
                        refusal.message
                    );
                }
            }
        }
        // A grant that a run already holds is held to the same limit at each later check.
        let mut record = crate::grant::record(&repo, &st).unwrap();
        assert!(crate::grant::held(&repo, &st).is_some());
        let far = adlc_evidence::read_grant(&top, &adlc_evidence::grant_ref(&ids[4]).unwrap())
            .unwrap()
            .unwrap();
        record.id = ids[4].clone();
        record.grant = String::from_utf8(far.grant).unwrap();
        record.commit = Some(String::from_utf8(far.raw).unwrap());
        std::fs::write(
            state::run_dir(&repo.common_dir, &st.run).join("grant.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        assert!(crate::grant::held(&repo, &st).is_none());
    }

    #[test]
    fn a_standing_grant_that_lasts_too_long_is_ignored_and_doctor_says_so() {
        let (top, repo, st) = run(
            "grant-standing-long",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous"}}),
        );
        let id = terminal_grant(&top, &grant_body(&["planApproval.sensitive-code"]), true);
        git(
            &top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        let refusal =
            crate::grant::bind_terminal(&repo, &st, adlc_evidence::STANDING_GRANT_REF, "standing")
                .unwrap_err();
        assert!(
            refusal.message.contains("more than 30 days"),
            "{}",
            refusal.message
        );
        assert!(crate::grant::record(&repo, &st).is_none());
        let line = crate::grant::standing_line(&top).unwrap();
        assert!(
            line.starts_with(&format!(
                "standing-grant: warning: {id} lasts more than 30 days; runs ignore it."
            )),
            "{line}"
        );
    }

    #[test]
    fn an_expired_standing_grant_is_ignored_and_doctor_says_so() {
        let (top, repo, st) = run(
            "grant-standing-expired",
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous"}}),
        );
        let mut expired = grant_body(&["planApproval.sensitive-code"]);
        expired["expires"] = json!("2026-01-01T00:00:00Z");
        let id = terminal_grant(&top, &expired, true);
        git(
            &top,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        let refusal =
            crate::grant::bind_terminal(&repo, &st, adlc_evidence::STANDING_GRANT_REF, "standing")
                .unwrap_err();
        assert!(refusal.message.contains("expired"), "{}", refusal.message);
        assert!(crate::grant::record(&repo, &st).is_none());
        let line = crate::grant::standing_line(&top).unwrap();
        assert!(
            line.starts_with(&format!(
                "standing-grant: warning: {id} expired at 2026-01-01T00:00:00Z; runs ignore it."
            )),
            "{line}"
        );
    }

    #[test]
    fn on_person_needed_stop_ends_a_run_that_needs_a_person() {
        for (value, stops) in [("stop", true), ("wait", false)] {
            let (_top, repo, mut st) = run(
                &format!("person-needed-{value}"),
                json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"strict","onPersonNeeded":value}}),
            );
            st.questions = vec![Question {
                id: "D1".into(),
                text: "Which format?".into(),
                options: vec!["CSV".into(), "JSON".into()],
                recommended: Some("CSV".into()),
                reason: None,
            }];
            st.waiting_for = state::WaitingFor::Owner;
            let engine = Engine::new(repo.top.clone(), crate::steps::stubs());
            assert_eq!(
                engine.settle_policy(&repo, &mut st, None).unwrap(),
                stops,
                "{value}"
            );
            if stops {
                assert_eq!(st.status, RunStatus::Stopped);
                assert!(st.questions.is_empty());
                assert_eq!(st.stopped.as_ref().unwrap()["by"], "policy");
                let notice = notice(&repo, &st).unwrap();
                assert!(notice.contains("onPersonNeeded is stop"), "{notice}");
                assert!(
                    notice.contains("the human gate questions needs a person"),
                    "{notice}"
                );
                assert_eq!(st.stopped.as_ref().unwrap()["gates"], json!(["questions"]));
            } else {
                assert_eq!(st.status, RunStatus::Open);
                assert_eq!(st.questions.len(), 1);
            }
        }
    }

    #[test]
    fn start_refuses_a_launch_grant_that_does_not_apply() {
        let keys = crate::testutil::temp_dir("grant-start-keys");
        let Some((key, public)) = grant_key(&keys) else {
            return;
        };
        let top = crate::testutil::temp_repo("grant-start");
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({"signing":{"mode":"unsigned"},"humanGates":{"level":"autonomous","grantKeys":[public]}}).to_string(),
        )
        .unwrap();
        git(&top, &["add", "--", ".adlc/config.json"]).unwrap();
        git(&top, &["commit", "-q", "-m", "Base"]).unwrap();
        // No origin: start must refuse before it reads the repository.
        let mut body = grant_body(&["planApproval.sensitive-code"]);
        body["request"] = json!(adlc_signals::grants::request_digest("Another change"));
        let path = signed_grant(&keys, &key, &body);
        let launch = crate::grant::LaunchGrant::from_value(Some(path.as_os_str())).unwrap();
        let engine = Engine::new(top.to_path_buf(), crate::steps::stubs()).with_grant(launch);
        let started =
            engine.handle(&json!({"op":"start","session":"grant","request":"Synthetic change"}));
        assert_eq!(started["ok"], false, "{started}");
        assert_eq!(started["refusal"]["code"], "grant", "{started}");
        assert!(
            started["refusal"]["message"]
                .as_str()
                .unwrap()
                .contains("another request"),
            "{started}"
        );
    }

    #[test]
    fn without_a_section_or_a_policy_decision_there_is_no_record() {
        let (_top, repo, mut st) = run("gate-record-none", json!({"signing":{"mode":"unsigned"}}));
        st.answers = vec![answer("D1", "CSV", AnswerBy::Owner, 10)];
        assert!(record(&repo, &st).is_none());
        assert!(
            crate::statements::gate_record_evidence(&repo, &st)
                .unwrap()
                .is_empty()
        );
    }
}
