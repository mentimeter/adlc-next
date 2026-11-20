//! Detect and explain stopped-run folders without changing them.
use crate::{
    existing_work::local,
    git::Repo,
    ids,
    refusal::Refusal,
    state::{self, RunStatus},
};

pub(crate) fn carried_run(repo: &Repo, base: &str, head: &str) -> Result<Option<String>, Refusal> {
    let paths = local::read(
        &repo.top,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--diff-filter=AM",
            "--name-only",
            "-z",
            base,
            head,
            "--",
            ".adlc/changes/",
        ],
    )?;
    Ok(paths
        .split('\0')
        .filter_map(|p| {
            p.strip_prefix(".adlc/changes/")?
                .strip_suffix("/ticket.json")
        })
        .filter(|id| ids::is_ticket_id(id))
        .find(|id| {
            state::load(&repo.common_dir, id).is_ok_and(|st| st.status == RunStatus::Stopped)
        })
        .map(str::to_owned))
}

pub(crate) fn refusal(id: &str) -> Refusal {
    let folder = format!(".adlc/changes/{id}");
    Refusal::new(
        "existing-work-stopped-run",
        format!(
            "This branch holds the folder of stopped run {id}, `{folder}/`. A stopped run cannot resume, and a new run cannot check the earlier commits while that folder is in the diff."
        ),
        format!(
            "Ask the owner. To check the earlier work with a new run, remove the folder in a commit: `git rm -r -- {folder}`, then `git commit -m \"chore: remove stopped run {id}\" -- {folder}`. Then call start again with the same request, or none. The new run checks every commit since the merge-base."
        ),
    )
}

pub(crate) fn add_certificate_notice(repo: &Repo, id: &str, text: &mut String) {
    let certified = adlc_evidence::read_chain(&repo.top, id)
        .ok()
        .and_then(|entries| entries.last().cloned())
        .and_then(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(&bytes).ok())
        .is_some_and(|statement| adlc_evidence::closing(&statement.predicate.step));
    if !certified {
        text.push_str(&format!(
            " Run {id} stopped before certification. A pull request check that needs a run's certificate stays failing until a run on this branch is certified."
        ));
    }
}

pub(crate) fn stop_notice(repo: &Repo, id: &str) -> String {
    let mut notice = format!(
        "Stopping keeps run {id}'s commits and its folder `.adlc/changes/{id}/`. It removes nothing and certifies nothing. A pull request check that accepts only one run folder fails while this folder is in the branch. To keep it out, remove it in a commit before another run starts here."
    );
    add_certificate_notice(repo, id, &mut notice);
    notice
}
