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

/// The two routes that remove the folder `folder` of stopped run `id` from the branch: the core's
/// page, and the owner's own commit in a session that cannot show the page. The stop notice and
/// the refusals `retroactive-stopped-run` and `confirmation-kind` name them in the same words.
pub(crate) fn removal_routes(id: &str, folder: &str) -> String {
    format!(
        "In a session that can show the core's page, call confirm with kind remove-stopped-run, params.run `{id}` and a short reason, and follow the reply's instruction to ask the owner. After the owner confirms, the core removes only that folder in one commit. In a session that cannot show the page, the owner removes the folder in one commit: `git rm -r -- {folder}`, then `git commit -m \"chore: remove stopped run {id}\" -- {folder}`."
    )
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
            "Ask the owner. To check the earlier work with a new run, remove the folder. {} Then call start again with the same request, or none. The new run checks every commit since the merge-base.",
            removal_routes(id, &folder)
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

/// What the folder of stopped run `id` does to the pull request check in the gate mode of the run
/// base, and the two routes that remove it, when the run's branch holds it. `None` when the
/// branch holds no folder.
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
    let mode = crate::signals::trusted_run_base(repo, &st)
        .ok()
        .flatten()
        .and_then(|base| adlc_gate::policy::BasePolicy::read(&repo.top, &base, None).ok())
        .map(|policy| policy.mode);
    let folder = format!(".adlc/changes/{folder}");
    Some(format!(
        "The branch holds its folder `{folder}/`. {} A new run here cannot check the earlier commits while the folder is in the branch. To remove it, ask the owner. {}",
        gate_sentence(mode),
        removal_routes(id, &folder)
    ))
}

/// What the pull request check does while the branch holds a stopped run's folder, in the gate
/// mode of the run base. `None` when the core cannot read the mode.
fn gate_sentence(mode: Option<adlc_gate::Mode>) -> String {
    match mode {
        Some(adlc_gate::Mode::Enforce) => "The gate of the run base is in enforce mode, so its pull request check fails while this folder is in the branch: the check accepts only one run folder.".into(),
        Some(mode) => format!(
            "The gate of the run base is in {} mode, so its pull request check reports this folder and does not fail.",
            if mode == adlc_gate::Mode::Warn { "warn" } else { "off" }
        ),
        None => "The core cannot read the gate mode of the run base. In enforce mode, the pull request check fails while this folder is in the branch. In warn or off mode, it reports the folder and does not fail.".into(),
    }
}

pub(crate) fn stop_notice(repo: &Repo, id: &str) -> String {
    crate::owner_message::OwnerNote::new("ADLC stopped the run.")
        .line("Your commits and the run folder stay on the branch.")
        .line("Nothing was removed.")
        .detail(stop_details(repo, id))
        .finish("restart.stop_notice")
        .render()
}

/// The old stop notice, kept as the details of the stop note.
pub(crate) fn stop_details(repo: &Repo, id: &str) -> String {
    let mut notice = format!(
        "Stopping keeps run {id}'s commits and its folder. It removes nothing and certifies nothing."
    );
    if let Some(removal) = folder_removal(repo, id) {
        notice.push(' ');
        notice.push_str(&removal);
    }
    if let Some(kept) = kept_findings(repo, id) {
        let count = kept["count"].as_u64().unwrap_or_default();
        let (them, path) = if count == 1 {
            ("it", "")
        } else {
            ("them", "s")
        };
        let place = match kept["record"].as_str() {
            Some(record) => format!("The run record `{record}` lists {them} under followUps."),
            None => format!(
                "The run's state folder lists {them} in `{}`.",
                kept["file"].as_str().unwrap_or_default()
            ),
        };
        notice.push_str(&format!(
            " Reviewers returned {count} finding{path} before the stop that no review round checked. The run keeps {them} as not fixed. {place}"
        ));
    }
    add_certificate_notice(repo, id, &mut notice);
    notice
}

/// The findings that reviewers returned before the stop of run `id` and that no review round
/// checked (contract §7.1, "Stop a run"): `{"count": n, "file": path}`, and `record` when the
/// run's branch holds the run folder: the run record that lists them. `file` is the file in the
/// run's state folder that keeps them. `None` when there are none.
pub(crate) fn kept_findings(repo: &Repo, id: &str) -> Option<serde_json::Value> {
    let st = state::load(&repo.common_dir, id).ok()?;
    let dir = state::run_dir(&repo.common_dir, id);
    let count = adlc_review::stopped::count(&repo.top, &dir, id, st.folder());
    if count == 0 {
        return None;
    }
    let file = dir.join(adlc_review::stopped::FILE);
    let mut kept = serde_json::json!({"count": count, "file": file.display().to_string()});
    if folder_removal(repo, id).is_some() {
        kept["record"] = serde_json::json!(crate::run_record::path(st.folder()));
    }
    Some(kept)
}
