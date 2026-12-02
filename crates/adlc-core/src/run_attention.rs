//! The `runs:` section of `adlc-next doctor`: each open run that needs attention, and what to do.
//!
//! It reads run data and writes nothing. A run needs attention when it has a leftover mutant, an
//! approval with an older schema, a check-group record of a core that is gone, or evidence from
//! another core version.
use crate::{dashboard, mutant_leftover, state};
use std::path::Path;

/// One run that needs attention.
#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub run: String,
    pub problem: String,
    pub next: String,
}

impl Finding {
    fn line(&self) -> String {
        format!(
            "runs: {}: {} Fix: {}",
            self.run,
            clean(&self.problem),
            clean(&self.next)
        )
    }
}

/// Run data is saved text. Keep it on one line and free of control characters.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The doctor lines for the repository that holds `common_dir`. `top` is its working tree.
pub fn lines(top: &Path, common_dir: &Path, branch: Option<&str>) -> Vec<String> {
    let (open, findings) = scan(top, common_dir, branch);
    if findings.is_empty() {
        return vec![format!("runs: ok ({open} open)")];
    }
    findings.iter().map(Finding::line).collect()
}

/// The number of open runs, and the findings, in run id order.
pub fn scan(top: &Path, common_dir: &Path, branch: Option<&str>) -> (usize, Vec<Finding>) {
    let runs_dir = state::runs_dir(common_dir);
    let mut names: Vec<String> = std::fs::read_dir(&runs_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| crate::ids::is_ticket_id(name))
        .collect();
    names.sort();
    let mut worktrees = dashboard::worktrees(common_dir);
    if !worktrees.iter().any(|(path, _)| path == top) {
        worktrees.push((top.to_path_buf(), branch.map(str::to_owned)));
    }
    let mut open = 0;
    let mut findings = Vec::new();
    for run in names {
        let dir = state::run_dir(common_dir, &run);
        let Ok(st) = state::load(common_dir, &run) else {
            continue;
        };
        if st.status != state::RunStatus::Open {
            continue;
        }
        open += 1;
        let mut add = |problem: String, next: String| {
            findings.push(Finding {
                run: run.clone(),
                problem,
                next,
            });
        };
        if let Some(left) = mutant_leftover::status_in(&worktrees, &st, &dir) {
            add(
                left["message"]
                    .as_str()
                    .unwrap_or("A mutant is left.")
                    .to_owned(),
                left["next"].as_str().unwrap_or("Call status.").to_owned(),
            );
        }
        let stale = adlc_packs::command::stale_recorded_groups(&dir);
        if !stale.is_empty() {
            add(
                format!(
                    "{} check command group(s) were left by a core that is gone.",
                    stale.len()
                ),
                "Call done or run adlc-next stop. Both end the left groups.".to_owned(),
            );
        }
        let chain = adlc_evidence::read_chain(top, &run).unwrap_or_default();
        let statements: Vec<adlc_evidence::Statement> = chain
            .iter()
            .filter_map(|(_, bytes)| serde_json::from_slice(bytes).ok())
            .collect();
        if older_approval_schema(top, &run, &dir, &st, &statements) {
            add(
                "The plan approval holds an older approval schema, so it covers nothing."
                    .to_owned(),
                "Call next. The core asks the owner to approve the plan again.".to_owned(),
            );
        }
        if let Some(last) = statements.last()
            && last.predicate.tool.version != crate::version()
        {
            add(
                format!(
                    "The run's last evidence came from core {}, and this core is {}.",
                    last.predicate.tool.version,
                    crate::version()
                ),
                "Run the run with one core version: update adlc-next, or stop the run and start it again."
                    .to_owned(),
            );
        }
    }
    (open, findings)
}

/// Whether the latest passing plan approval holds a schema 2 digest: the schema 2 digest of the
/// current plan, or a digest whose saved request has no `schema` field.
fn older_approval_schema(
    top: &Path,
    run: &str,
    dir: &Path,
    st: &state::RunState,
    statements: &[adlc_evidence::Statement],
) -> bool {
    let Some(approval) = statements.iter().rev().find(|s| {
        s.predicate.step == "plan-approval"
            && s.predicate.eval == st.eval
            && s.predicate.result == adlc_evidence::StepResult::Pass
    }) else {
        return false;
    };
    let Some(evidence) = adlc_evidence::approval_evidence(&approval.predicate.evidence) else {
        return false;
    };
    let digest = evidence.plan;
    if let Ok(covered) = crate::planning::covered_plan(top, run)
        && digest != covered.hash()
        && digest == covered.hash_v2()
    {
        return true;
    }
    let Some(suffix) = digest.get(7..19) else {
        return false;
    };
    std::fs::read(dir.join("approvals").join(format!("{suffix}.json")))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|request| request.get("schema").is_none() && request["hash"] == digest)
}
