//! Checked-step statements. The engine must record evidence before advancing.
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
};
use adlc_evidence::{
    PREDICATE_TYPE, Predicate, STATEMENT_TYPE, Statement, StepResult, Subject, Tool,
};
use std::{path::Path, process::Command};

fn checked(step: &str) -> bool {
    matches!(
        step,
        "test-first" | "build" | "static-checks" | "mutation" | "review" | "second-opinion"
    )
}

fn failure(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

fn git(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    let output = Command::new("git")
        .current_dir(top)
        .args(args)
        .output()
        .map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot run git: {error}."),
                "Install git and put it on PATH, then retry done.",
            )
        })?;
    if !output.status.success() {
        return Err(Refusal::new(
            "evidence",
            String::from_utf8_lossy(&output.stderr).trim(),
            "Fix the git error, then retry done.",
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}

/// Record the checked commit before advancing. A failed push leaves its local tip
/// intact, so a retry publishes that same statement rather than appending another.
pub fn record(repo: &Repo, st: &RunState, step: &str) -> Result<(), Refusal> {
    if !checked(step) {
        return Ok(());
    }
    let head = git(&repo.top, &["rev-parse", "--verify", "HEAD^{commit}"]).map_err(|error| {
        Refusal::new(
            "evidence",
            error.message,
            "Make the first commit, then retry done.",
        )
    })?;
    let entries = adlc_evidence::read_chain(&repo.top, &st.run).map_err(failure)?;
    if let Some((_, bytes)) = entries.last() {
        let last: Statement = serde_json::from_slice(bytes).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot read the last statement: {error}."),
                "Restore the certificate ref, then retry done.",
            )
        })?;
        if last.predicate.step == step
            && last
                .subject
                .iter()
                .any(|s| s.name == "change" && s.digest.git_commit == head)
        {
            adlc_evidence::check_chain(&repo.top, &st.run, &adlc_evidence::Verify::Unsigned)
                .map_err(failure)?;
            if git(&repo.top, &["remote"])?
                .lines()
                .any(|remote| remote == "origin")
            {
                adlc_evidence::push(&repo.top, "origin", &st.run).map_err(failure)?;
            }
            return Ok(());
        }
    }
    let base = git(
        &repo.top,
        &["rev-parse", "--verify", "refs/remotes/origin/HEAD"],
    )
    .ok()
    .filter(|base| git(&repo.top, &["merge-base", base, &head]).is_ok());
    let dirty = !git(
        &repo.top,
        &["status", "--porcelain", "--untracked-files=all"],
    )?
    .is_empty();
    let statement = Statement {
        _type: STATEMENT_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest: adlc_evidence::subject(&repo.top, "HEAD", base.as_deref()).map_err(failure)?,
        }],
        predicate_type: PREDICATE_TYPE.into(),
        predicate: Predicate {
            ticket: st.run.clone(),
            step: step.into(),
            result: if dirty {
                StepResult::NeedsAttention
            } else {
                StepResult::Pass
            },
            signals: crate::signals::signal_ids(&state::run_dir(&repo.common_dir, &st.run))?,
            reviewers: vec![],
            missing_capabilities: vec![],
            evidence: vec![],
            tool: Tool {
                version: crate::version().into(),
                policy: None,
            },
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    };
    adlc_evidence::append(
        &repo.top,
        &st.run,
        statement,
        &crate::signing::load_for_approval(&repo.top)?.signer,
    )
    .map_err(failure)?;
    Ok(())
}

/// A certificate push can fail after its local write. Preserve the existing
/// publication log in that case, but never finish after a failed local write.
pub fn closed(repo: &Repo, st: &RunState) -> Result<bool, Refusal> {
    adlc_evidence::check_chain(&repo.top, &st.run, &adlc_evidence::Verify::Unsigned)
        .map_err(failure)?;
    let entries = adlc_evidence::read_chain(&repo.top, &st.run).map_err(failure)?;
    let Some((_, bytes)) = entries.last() else {
        return Ok(false);
    };
    let last: Statement = serde_json::from_slice(bytes).map_err(|error| {
        Refusal::new(
            "evidence",
            format!("Cannot read the last statement: {error}."),
            "Restore the certificate ref, then retry done.",
        )
    })?;
    let reference = st.branch.as_ref().map_or_else(
        || "HEAD^{commit}".into(),
        |branch| format!("refs/heads/{branch}^{{commit}}"),
    );
    let head = git(&repo.top, &["rev-parse", "--verify", &reference])?;
    Ok(
        matches!(last.predicate.step.as_str(), "certificate" | "minimal")
            && last
                .subject
                .iter()
                .any(|s| s.name == "change" && s.digest.git_commit == head),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_checked_steps_get_run_statements() {
        for step in [
            "test-first",
            "build",
            "static-checks",
            "mutation",
            "review",
            "second-opinion",
        ] {
            assert!(super::checked(step), "{step}");
        }
        for step in [
            "plan",
            "questions",
            "plan-approval",
            "certificate",
            "minimal",
            "custom",
        ] {
            assert!(!super::checked(step), "{step}");
        }
    }
}
