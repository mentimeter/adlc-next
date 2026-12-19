//! Detect and explain stopped-run folders. The confirm kind `remove-stopped-run`
//! ([`crate::stopped_run_page`]) removes one.
use crate::{
    git::Repo,
    ids,
    refusal::Refusal,
    retroactive::local,
    state::{self, RunStatus},
};

pub(crate) fn carried_run(repo: &Repo, base: &str, head: &str) -> Result<Option<String>, Refusal> {
    Ok(carried_runs(repo, base, head)?.into_iter().next())
}

/// The stopped runs whose ticket the commits from `base` to `head` add or change.
pub(crate) fn carried_runs(repo: &Repo, base: &str, head: &str) -> Result<Vec<String>, Refusal> {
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
            let folder = p
                .strip_prefix(".adlc/changes/")?
                .strip_suffix("/ticket.json")?;
            state::run_for_folder(&repo.common_dir, folder)
        })
        .filter(|id| ids::is_ticket_id(id))
        .filter(|id| {
            state::load(&repo.common_dir, id).is_ok_and(|st| st.status == RunStatus::Stopped)
        })
        .collect())
}

/// The refusal for a branch that holds stopped run `id`, whose folder under `.adlc/changes/`
/// is `folder`.
pub(crate) fn refusal(id: &str, folder: &str) -> Refusal {
    let folder = format!(".adlc/changes/{folder}");
    Refusal::new(
        "retroactive-stopped-run",
        format!(
            "This branch holds the folder of stopped run {id}, `{folder}/`. A stopped run cannot resume, and a new run cannot check the earlier commits while that folder is in the diff."
        ),
        format!(
            "Ask the owner. To check the earlier work with a new run, call confirm with kind remove-stopped-run, params.run `{id}` and a short reason, and follow the reply's instruction to ask the owner. After the owner confirms, the core removes only that folder in one commit. Then call start again with the same request, or none. The new run checks every commit since the merge-base. Without the page, the owner removes the folder in a commit: `git rm -r -- {folder}`, then `git commit -m \"chore: remove stopped run {id}\" -- {folder}`."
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

/// What the owner can do with the folder of stopped run `id`, when the run's branch holds it:
/// the `confirm` kind `remove-stopped-run`. `None` when the branch holds no folder.
pub(crate) fn folder_removal(repo: &Repo, id: &str) -> Option<String> {
    let st = state::load(&repo.common_dir, id).ok()?;
    let folder = st.folder();
    let tip = match &st.branch {
        Some(branch) => format!("refs/heads/{branch}"),
        None => "HEAD".to_owned(),
    };
    let listed = crate::rebase::trusted(
        &repo.top,
        &[
            "ls-tree",
            "--name-only",
            &tip,
            "--",
            &format!(".adlc/changes/{folder}/"),
        ],
        false,
    )
    .ok()?;
    if !listed.status.success() || listed.stdout.is_empty() {
        return None;
    }
    Some(format!(
        "The branch holds its folder `.adlc/changes/{folder}/`. A pull request check that accepts only one run folder fails while this folder is in the branch, and a new run here cannot check the earlier commits. To remove it, call confirm with kind remove-stopped-run, params.run `{id}` and a short reason, and follow the reply's instruction to ask the owner. After the owner confirms, the core removes only that folder in one commit. Do not remove the folder by hand."
    ))
}

pub(crate) fn stop_notice(repo: &Repo, id: &str) -> String {
    let mut notice = format!(
        "Stopping keeps run {id}'s commits and its folder. It removes nothing and certifies nothing."
    );
    if let Some(removal) = folder_removal(repo, id) {
        notice.push(' ');
        notice.push_str(&removal);
    }
    add_certificate_notice(repo, id, &mut notice);
    notice
}
