//! One decision for each stop after planning (contract §7.2, "Rules for `done`: the
//! automatic retry"). A stop is a step that the agent cannot pass on its own: its tries ran out, it
//! reported a blocker, or its reminders were spent. ADLC first gives the agent a new round
//! for the cause. It asks the owner only for a typed [`Need`], and ends the run at a round limit.
use crate::git::Repo;
use crate::state::{Need, RunState};
use adlc_paths::config::RoundLimits;

/// The path that reached the stop decision. Each log event names its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StopPath {
    /// The tries at a step ran out.
    Tries,
    /// A `done` repeated on the same checkout.
    UnchangedRepeat,
    /// Setup refusals reached the cap.
    Setup,
    /// The reminders after a turn end ran out.
    SpentReminders,
    /// A command stopped at its time limit.
    TimeLimit,
    /// The agent reported a blocker.
    #[serde(rename = "report", alias = "blocker")]
    Blocker,
}

impl StopPath {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Tries => "tries",
            Self::UnchangedRepeat => "unchanged-repeat",
            Self::Setup => "setup",
            Self::SpentReminders => "spent-reminders",
            Self::TimeLimit => "time-limit",
            Self::Blocker => "report",
        }
    }
}

/// What ADLC does at a stop.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    /// The agent gets a new round for the cause: new tries and new reminders.
    Round,
    /// The owner is asked, for this need.
    Ask(Need),
    /// A round limit is reached: the run ends with no question.
    Limit(Limit),
}

/// The limit that a stop reached.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Limit {
    /// The config key: `rounds.perCause`, `rounds.perRun` or `rounds.maxCostUsd`.
    pub key: &'static str,
    /// Rounds, or US dollars for `rounds.maxCostUsd`.
    pub value: f64,
}

/// Why ADLC ended a run at a stop: the reached limit, and the owner's sentence when a
/// dollar limit was set and the cost was not known.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Ending {
    pub limit: Option<Limit>,
    pub cost_note: Option<String>,
    /// The first sentence of the end report, for a stop that is not a failed check.
    pub intro: Option<String>,
}

/// The run's cost so far in US dollars, and whether the harness reported all of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cost {
    pub value: f64,
    pub complete: bool,
}

/// The decision at a stop. `need` is set only when the owner alone can act on the cause.
/// `cause_rounds` and `run_rounds` are the rounds that ADLC already gave. A dollar limit
/// counts only for a complete cost: a partial cost is a lower bound, never enforced.
pub(crate) fn decide(
    need: Option<Need>,
    cause_rounds: u32,
    run_rounds: u32,
    limits: RoundLimits,
    cost: Option<Cost>,
) -> Outcome {
    decide_with_route(need, cause_rounds, run_rounds, limits, cost, false)
}

/// Like [`decide`], with `plan_route` set when a feedback round routes a plan need. A reached
/// round or cost limit on that path asks the owner instead of ending the run.
pub(crate) fn decide_with_route(
    need: Option<Need>,
    cause_rounds: u32,
    run_rounds: u32,
    limits: RoundLimits,
    cost: Option<Cost>,
    plan_route: bool,
) -> Outcome {
    if let Some(need) = need {
        return Outcome::Ask(need);
    }
    if let (Some(max), Some(cost)) = (limits.max_cost_usd, cost)
        && cost.complete
        && cost.value >= max
    {
        return if plan_route {
            Outcome::Ask(Need::Decision)
        } else {
            Outcome::Limit(Limit {
                key: "rounds.maxCostUsd",
                value: max,
            })
        };
    }
    if run_rounds >= limits.per_run {
        return if plan_route {
            Outcome::Ask(Need::Decision)
        } else {
            Outcome::Limit(Limit {
                key: "rounds.perRun",
                value: f64::from(limits.per_run),
            })
        };
    }
    if cause_rounds >= limits.per_cause {
        return if plan_route {
            Outcome::Ask(Need::Decision)
        } else {
            Outcome::Limit(Limit {
                key: "rounds.perCause",
                value: f64::from(limits.per_cause),
            })
        };
    }
    Outcome::Round
}

/// The owner's sentence when a dollar limit is set and the cost is not known in full: ADLC
/// did not check the limit.
pub(crate) fn unchecked_cost_sentence(limits: RoundLimits, cost: Option<Cost>) -> Option<String> {
    let max = limits.max_cost_usd?;
    if cost.is_some_and(|cost| cost.complete) {
        return None;
    }
    let max = crate::lower_bound::usd(max, true)?;
    Some(format!(
        "The cost of the run was not known: the harness did not report all of it. So ADLC did not check the {max} limit of `rounds.maxCostUsd`."
    ))
}

/// The run's cost from its log and usage records, as `status` shows it. None when unknown.
pub(crate) fn cost(repo: &Repo, st: &RunState) -> Option<Cost> {
    let dir = crate::state::run_dir(&repo.common_dir, &st.run);
    let log = std::fs::read_to_string(dir.join("log.jsonl")).ok()?;
    let entries: Vec<serde_json::Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let usage = crate::run_usage::summary(&dir, &entries, st, crate::engine::now_millis());
    let cost = &usage["costUsd"];
    Some(Cost {
        value: cost["value"].as_f64()?,
        complete: cost["complete"] == true,
    })
}

/// The need of a handover after the tries at a step: an owner fix when the refusal names one,
/// else a decision.
pub(crate) fn need_of(facts: &crate::state::RefusalFacts) -> Need {
    if facts.owner_fix.is_some() {
        Need::OwnerFix
    } else {
        Need::Decision
    }
}

/// The key of a cause at `step`: the refusal's cause, or `tries` for a refusal with none.
pub(crate) fn cause_key(step: &str, cause: Option<&str>) -> String {
    format!("{step}:{}", cause.unwrap_or("tries"))
}

/// The rounds that ADLC already gave for `key`. A run saved before the round count
/// recorded only that it retried a step once, in `auto_retried`: that step's rounds are spent,
/// so the run ends at the step as it did when it was saved.
pub(crate) fn cause_rounds(st: &RunState, key: &str) -> u32 {
    let step = key.split_once(':').map_or(key, |(step, _)| step);
    if legacy(st, step) {
        return u32::MAX;
    }
    st.rounds.get(key).copied().unwrap_or(0)
}

/// Whether `step` was retried under the rule before the round count.
fn legacy(st: &RunState, step: &str) -> bool {
    st.auto_retried.contains(step)
        && !st
            .rounds
            .keys()
            .any(|key| key.split_once(':').is_some_and(|(s, _)| s == step))
}

/// All rounds that ADLC gave in the run. A step retried before the round count counts one.
pub(crate) fn run_rounds(st: &RunState) -> u32 {
    let legacy = st
        .auto_retried
        .iter()
        .filter(|step| legacy(st, step))
        .count() as u32;
    st.rounds.values().sum::<u32>() + legacy
}

/// Counts a round for `key`.
pub(crate) fn take_round(st: &mut RunState, key: &str) {
    *st.rounds.entry(key.to_string()).or_default() += 1;
}

/// The round limits of the run, from the run base's `.adlc/config.json`. A config that cannot
/// be read keeps the defaults: the step's own config check names the problem.
pub(crate) fn limits(repo: &Repo, st: &RunState) -> RoundLimits {
    crate::signals::run_base_config(repo, st)
        .ok()
        .flatten()
        .and_then(|config| adlc_paths::config::round_limits(&config).ok())
        .unwrap_or_default()
}

/// The owner's sentence for a reached limit.
pub(crate) fn limit_sentence(limit: Limit) -> String {
    match limit.key {
        "rounds.maxCostUsd" => format!(
            "The run cost reached {}, the limit of `rounds.maxCostUsd` in .adlc/config.json, so ADLC gave no more rounds.",
            crate::lower_bound::usd(limit.value, true).unwrap_or_default()
        ),
        "rounds.perRun" => format!(
            "The run used its {} automatic rounds, the limit of `rounds.perRun` in .adlc/config.json.",
            limit.value
        ),
        _ => format!(
            "ADLC already gave the agent {} automatic rounds for this cause, the limit of `rounds.perCause` in .adlc/config.json.",
            limit.value
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Line {
        id: String,
        path: StopPath,
        need: Option<Need>,
        cause_rounds: u32,
        run_rounds: u32,
        #[serde(default)]
        limits: Option<(u32, u32)>,
        expect: String,
        #[serde(default)]
        limit: Option<String>,
        #[serde(default)]
        max_cost_usd: Option<f64>,
        #[serde(default)]
        cost: Option<VectorCost>,
        #[serde(default)]
        cost_unchecked: bool,
        #[serde(default)]
        plan_need: bool,
    }

    #[derive(serde::Deserialize)]
    struct VectorCost {
        value: f64,
        complete: bool,
    }

    #[test]
    fn the_stop_decision_follows_its_vectors() {
        let vectors = include_str!("../../../conformance/vectors/run-state/stop-decision.jsonl");
        let mut count = 0;
        for line in vectors.lines().filter(|line| !line.trim().is_empty()) {
            let line: Line = serde_json::from_str(line).unwrap();
            assert!(!line.path.as_str().is_empty(), "{}", line.id);
            let mut limits = line
                .limits
                .map_or_else(RoundLimits::default, |(c, r)| RoundLimits {
                    per_cause: c,
                    per_run: r,
                    max_cost_usd: None,
                });
            limits.max_cost_usd = line.max_cost_usd;
            let cost = line.cost.as_ref().map(|cost| Cost {
                value: cost.value,
                complete: cost.complete,
            });
            assert_eq!(
                unchecked_cost_sentence(limits, cost).is_some(),
                line.cost_unchecked,
                "{}",
                line.id
            );
            let got = decide_with_route(
                line.need,
                line.cause_rounds,
                line.run_rounds,
                limits,
                cost,
                line.plan_need,
            );
            let (kind, limit) = match got {
                Outcome::Round => ("round", None),
                Outcome::Ask(need) => {
                    assert_eq!(Some(need), line.need, "{}", line.id);
                    ("ask", None)
                }
                Outcome::Limit(limit) => ("limit", Some(limit.key.to_string())),
            };
            assert_eq!(kind, line.expect, "{}", line.id);
            assert_eq!(limit, line.limit, "{}", line.id);
            count += 1;
        }
        assert!(count >= 10, "{count}");
    }

    #[test]
    fn a_run_saved_before_the_round_count_keeps_its_spent_retry() {
        let mut st = crate::state::tests::sample();
        st.auto_retried.insert("build".into());
        // (rounds saved, key asked, cause rounds, run rounds)
        type Row = (&'static [(&'static str, u32)], &'static str, u32, u32);
        let rows: [Row; 3] = [
            (&[], "build:tries", u32::MAX, 1),
            (&[("build:tests-red", 1)], "build:tries", 0, 1),
            (&[("build:tests-red", 1)], "build:tests-red", 1, 1),
        ];
        for (saved, key, cause, run) in rows {
            st.rounds = saved.iter().map(|(k, n)| (k.to_string(), *n)).collect();
            assert_eq!(cause_rounds(&st, key), cause, "{key} {saved:?}");
            assert_eq!(run_rounds(&st), run, "{key} {saved:?}");
        }
    }
}
