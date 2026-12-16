use super::{Refusal, Repo, RunState, committed_test_diff};
use crate::planning;
use adlc_ticket::{approval, plan, program::Lookup, spec::Section};

pub(crate) fn check(
    repo: &Repo,
    st: &RunState,
    head: &str,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<(), Refusal> {
    let path = repo
        .top
        .join(format!(".adlc/changes/{}/spec.md", st.folder()));
    let section = Section::OutsideStates;
    // Runs without this optional section keep their existing test-first checks.
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(());
    };
    if !text
        .lines()
        .any(|line| line.trim_end().strip_prefix("## ") == Some(section.name()))
    {
        return Ok(());
    }
    let plan = plan::check_plan(
        &repo.top,
        &st.run,
        st.folder(),
        &Lookup::from_env(&repo.top),
    )
    .map_err(planning::problems)?;
    if plan.spec.section(section).is_none() {
        return Ok(());
    }
    let covered = approval::covered_ticket(&plan.spec, &plan.ticket);
    if !planning::has_approval_for_digest(&repo.top, &st.run, mode, &covered.hash())? {
        return Err(Refusal::new(
            "outside-states",
            "Approval does not cover the current plan's ## Outside states.",
            "Restore the approved plan, or start a new run and get the revised plan approved.",
        ));
    }
    let tests =
        super::TestFiles::of_run(&repo.top, &crate::state::run_dir(&repo.common_dir, &st.run))?;
    let diff = committed_test_diff(&repo.top, st, head, &tests)?;
    let uncovered = plan.spec.uncovered_outside_states(|path| {
        diff.files.iter().any(|file| {
            file.path == path
                && file.new.is_some()
                && file.new != file.old
                && !file.binary
                && !file.symlink_changed
        })
    });
    if uncovered.is_empty() {
        return Ok(());
    }
    Err(Refusal::new(
        "outside-states",
        format!(
            "No test file changed for these outside states: {}.",
            uncovered.join(", ")
        ),
        "Write the named tests in files that match a pack's testFiles globs or test.dataFiles globs, commit them, then call done. If a state cannot happen, give a reason in the plan and get it approved in a new run.",
    ))
}
