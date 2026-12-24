//! Which request goes to the kept copy of the build that started its run (contract §13, "The kept
//! build"). The answer comes before the request writes anything.
use super::Engine;
use crate::kept_forward::{FORWARDED_ENV, Forward};
use crate::steps::Preview;
use crate::{git, state, steps};
use serde_json::Value;
use std::collections::BTreeSet;

impl Engine {
    /// The kept copy that `req` goes to, or `None` when this build answers the request itself.
    ///
    /// The kept build is used only after the rules of §13 gave no way on: the runs that the
    /// request concerns are each refused by [`steps::StepTable::preview`] (not carried, not taken
    /// back a step), and every one of them records the same build, whose kept copy passes every
    /// use check ([`crate::kept_build::usable_hash`]). In every other case, including a request
    /// that concerns a run that this build can read, the answer is `None` and the request is
    /// refused or answered as without a kept copy.
    ///
    /// It reads only. It is never `Some` for a `start` request, for a process that already is a
    /// forward, in an eval process or for an eval run, on a system without Unix file modes, or when
    /// this build cannot hash itself. A run bound by this build never goes to a copy of itself.
    pub fn kept_build_for(&self, req: &Value) -> Option<Forward> {
        if std::env::var_os(FORWARDED_ENV).is_some() {
            return None;
        }
        // An eval process or an eval run never runs a kept copy (contract §13).
        if self.eval.is_some() || crate::eval::process_env().is_some() {
            return None;
        }
        // A new run starts with this build, whatever an old run needs.
        if req["op"].as_str().is_none_or(|op| op == "start") {
            return None;
        }
        let session = req["session"]
            .as_str()
            .filter(|session| state::valid_session_id(session))?;
        // Without a folder of kept builds beside this binary, no copy can pass the use checks.
        // This file system check comes before the first git start of the request.
        let folder = crate::kept_build::running_folder()?;
        std::fs::symlink_metadata(&folder).ok()?;
        let repo = git::discover(self.cwd()).ok()?;
        let open = state::open_runs(&repo.common_dir);
        let dir = |run: &str| state::run_dir(&repo.common_dir, run);
        // Cheap first: most requests concern no run that this build refuses.
        let refused: BTreeSet<&str> = open
            .iter()
            .filter(|run| self.table.preview(&dir(&run.run)) == Preview::Refuse)
            .map(|run| run.run.as_str())
            .collect();
        if refused.is_empty() {
            return None;
        }
        let target = req["run"]
            .as_str()
            .or_else(|| req["params"]["run"].as_str());
        let concerned: Vec<&state::RunState> = match target {
            Some(target) => open.iter().filter(|run| run.run == target).collect(),
            None => {
                // The runs that govern the session, as the guard finds them.
                let parent = req["parentSession"]
                    .as_str()
                    .filter(|parent| state::valid_session_id(parent));
                let (lookup, _) = crate::lookup::StoreLookup::for_guard(
                    &repo,
                    &self.table,
                    session,
                    parent,
                    true,
                );
                let governing = lookup.governing_runs();
                open.iter()
                    .filter(|run| governing.iter().any(|known| known.run == run.run))
                    .collect()
            }
        };
        if concerned.is_empty()
            || concerned
                .iter()
                .any(|run| run.eval || !refused.contains(run.run.as_str()))
        {
            return None;
        }
        let own = crate::kept_build::running_sha256()?;
        let mut chosen: Option<Forward> = None;
        for run in concerned {
            let run_dir = dir(&run.run);
            let sha256 = steps::recorded_sha256(&run_dir)?;
            let table = steps::saved_fixture_table(&run_dir);
            if let Some(chosen) = &chosen {
                // Several runs go to one copy only when they need the same build and table.
                if chosen.sha256 != sha256 || chosen.table != table {
                    return None;
                }
                continue;
            }
            if sha256 == own {
                return None;
            }
            let kept = crate::kept_build::usable_hash(&folder, &sha256).ok()?;
            chosen = Some(Forward {
                build: kept.build.or_else(|| steps::recorded_build(&run_dir)),
                path: kept.path,
                sha256,
                table,
            });
        }
        chosen
    }
}
