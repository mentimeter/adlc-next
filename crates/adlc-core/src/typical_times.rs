//! The typical time of each step, for the progress of a run in the dashboard (contract §7.1,
//! "Dashboard", "The Phase column").
//!
//! This is a measurement for display only. No check, gate or reply of a run reads it.
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// The most finished runs that count, newest first. Older runs drop out, so a change to the
/// core, a pack or the repository shows in the times after this many runs.
pub(crate) const RUNS: usize = 20;

/// The median active time of each step in the latest finished runs of a repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Typical {
    /// The first visit of each step in a run.
    pub first: BTreeMap<String, u64>,
    /// The second and each later visit of each step in a run, such as a feedback round.
    pub later: BTreeMap<String, u64>,
}

impl Typical {
    /// The typical time of a visit of `step`. A later visit without a time of its own takes the
    /// time of the first visit.
    pub fn of(&self, step: &str, later: bool) -> Option<u64> {
        let first = self.first.get(step).copied();
        if later {
            self.later.get(step).copied().or(first)
        } else {
            first
        }
    }

    /// The times of the first [`RUNS`] finished runs of `logs`, which come newest first. A run
    /// that the log does not leave finished counts in no time.
    pub fn from_logs(logs: impl IntoIterator<Item = Vec<Value>>) -> Self {
        let mut first: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        let mut later: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for visits in logs
            .into_iter()
            .filter_map(|entries| crate::timing::visit_times(&entries))
            .take(RUNS)
        {
            for visit in visits {
                let times = if visit.later { &mut later } else { &mut first };
                times.entry(visit.step).or_default().push(visit.active_ms);
            }
        }
        let median = |times: BTreeMap<String, Vec<u64>>| {
            times
                .into_iter()
                .filter_map(|(step, mut ms)| {
                    ms.sort_unstable();
                    Some((step, crate::stats::percentile(&ms, 50)?))
                })
                .collect()
        };
        Self {
            first: median(first),
            later: median(later),
        }
    }

    /// The times of the repository whose shared git folder is `common_dir`. It reads the logs
    /// newest first and stops after [`RUNS`] finished runs. Logs that cannot be read add nothing.
    pub fn read(common_dir: &Path) -> Self {
        Self::from_logs(crate::stats::newest_logs(common_dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An accepted reply at `ts` that opens `step`, or finishes the run with `None`.
    fn line(op: &str, ts: u64, step: Option<&str>, waiting: &str) -> Value {
        let reply = match step {
            Some(step) => json!({"ok": true, "step": step, "waitingFor": waiting}),
            None => json!({"ok": true, "step": null, "position": [2, 2], "waitingFor": waiting}),
        };
        json!({"ts": ts, "ms": 1, "request": {"op": op}, "reply": reply})
    }

    #[test]
    fn typical_times_count_active_visits_of_the_latest_finished_runs() {
        let min = 60_000;
        // build 10 min, review 5 min of which 4 wait for the owner, build again 2 min.
        let finished = |build: u64| {
            vec![
                line("start", 0, Some("build"), "agent"),
                line("done", build * min, Some("review"), "owner"),
                line("answer", (build + 4) * min, Some("review"), "agent"),
                line("done", (build + 5) * min, Some("build"), "agent"),
                line("done", (build + 7) * min, None, "agent"),
            ]
        };
        let open = vec![line("start", 0, Some("build"), "agent")];
        let stopped = vec![
            line("start", 0, Some("build"), "agent"),
            json!({"ts": min, "ms": 1, "request": {"op": "stop"}, "reply": {"ok": true, "status": "stopped"}}),
        ];
        // (name, logs newest first, build first, build later, review)
        let older = std::iter::repeat_n(finished(100), RUNS);
        type Case = (
            &'static str,
            Vec<Vec<Value>>,
            Option<u64>,
            Option<u64>,
            Option<u64>,
        );
        let cases: Vec<Case> = vec![
            ("no run", vec![], None, None, None),
            (
                "one finished run",
                vec![finished(10)],
                Some(10 * min),
                Some(2 * min),
                Some(min),
            ),
            (
                "open and stopped runs count in no time",
                vec![open.clone(), stopped, finished(10)],
                Some(10 * min),
                Some(2 * min),
                Some(min),
            ),
            (
                "the median of three runs",
                vec![finished(30), finished(10), finished(20)],
                Some(20 * min),
                Some(2 * min),
                Some(min),
            ),
            (
                "older runs beyond the limit drop out",
                std::iter::repeat_n(finished(10), RUNS)
                    .chain(older)
                    .collect(),
                Some(10 * min),
                Some(2 * min),
                Some(min),
            ),
        ];
        for (name, logs, build, build_later, review) in cases {
            let typical = Typical::from_logs(logs);
            assert_eq!(typical.of("build", false), build, "{name}");
            assert_eq!(typical.of("build", true), build_later, "{name}");
            assert_eq!(typical.of("review", false), review, "{name}");
            // A later visit without its own time takes the first visit's time.
            assert_eq!(typical.of("review", true), review, "{name}");
        }
    }
}
