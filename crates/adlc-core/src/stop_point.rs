//! One decision for each stop after planning (contract §7.2, "Rules for `done`: the
//! automatic retry"). A stop is a step that the agent cannot pass on its own: its tries ran out, it
//! reported a blocker, or its reminders were spent. The core first gives the agent a new round
//! for the cause. It asks the owner only for a typed [`Need`], and ends the run at a round limit.
use crate::git::Repo;
use crate::state::{Need, RunState};
use adlc_paths::config::RoundLimits;

/// What the core does at a stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The agent gets a new round for the cause: new tries and new reminders.
    Round,
    /// The owner is asked, for this need.
    Ask(Need),
    /// A round limit is reached: the run ends with no question.
    Limit(Limit),
}

/// The round limit that a stop reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limit {
    /// The config key: `rounds.perCause` or `rounds.perRun`.
    pub key: &'static str,
    pub value: u32,
}

/// The decision at a stop. `need` is set only when the owner alone can act on the cause.
/// `cause_rounds` and `run_rounds` are the rounds that the core already gave.
pub(crate) fn decide(
    need: Option<Need>,
    cause_rounds: u32,
    run_rounds: u32,
    limits: RoundLimits,
) -> Outcome {
    if let Some(need) = need {
        return Outcome::Ask(need);
    }
    if run_rounds >= limits.per_run {
        return Outcome::Limit(Limit {
            key: "rounds.perRun",
            value: limits.per_run,
        });
    }
    if cause_rounds >= limits.per_cause {
        return Outcome::Limit(Limit {
            key: "rounds.perCause",
            value: limits.per_cause,
        });
    }
    Outcome::Round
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

/// The rounds that the core already gave for `key`. A run saved before the round count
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

/// All rounds that the core gave in the run. A step retried before the round count counts one.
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
        "rounds.perRun" => format!(
            "The run used its {} automatic rounds, the limit of `rounds.perRun` in .adlc/config.json.",
            limit.value
        ),
        _ => format!(
            "The core already gave the agent {} automatic rounds for this cause, the limit of `rounds.perCause` in .adlc/config.json.",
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
        need: Option<Need>,
        cause_rounds: u32,
        run_rounds: u32,
        #[serde(default)]
        limits: Option<(u32, u32)>,
        expect: String,
        #[serde(default)]
        limit: Option<String>,
    }

    #[test]
    fn the_stop_decision_follows_its_vectors() {
        let vectors = include_str!("../../../conformance/vectors/run-state/stop-decision.jsonl");
        let mut count = 0;
        for line in vectors.lines().filter(|line| !line.trim().is_empty()) {
            let line: Line = serde_json::from_str(line).unwrap();
            let limits = line
                .limits
                .map_or_else(RoundLimits::default, |(c, r)| RoundLimits {
                    per_cause: c,
                    per_run: r,
                });
            let got = decide(line.need, line.cause_rounds, line.run_rounds, limits);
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
        assert!(count >= 8, "{count}");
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
