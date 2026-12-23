//! Git lookups of run folders. The folder names live in adlc-base.
pub use adlc_base::run_folder::*;

/// The folders of `run` under `.adlc/changes/` in the tree of `commit`.
///
/// A folder named by the run id is the run's folder. A readable folder counts only when its
/// `ticket.json` holds the run id. The result is empty when the tree holds neither. More than
/// one result means the tree holds two folders for one run.
pub fn in_tree(
    repo: &std::path::Path,
    commit: &str,
    run: &str,
) -> Result<Vec<String>, crate::Error> {
    // A listing of a full commit id cannot change, so a request reads it once.
    let args = [
        "--literal-pathspecs",
        "ls-tree",
        "-z",
        "--name-only",
        commit,
        "--",
        ".adlc/changes/",
    ];
    let listing =
        crate::memo::reuse_object_output(repo, &args, || crate::git::run(repo, &args, &[]))?;
    let mut found = Vec::new();
    for path in listing.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        let Some(name) = std::str::from_utf8(path)
            .ok()
            .and_then(|p| p.strip_prefix(".adlc/changes/"))
        else {
            continue;
        };
        if !valid(name) || !belongs(name, run) {
            continue;
        }
        if name == run {
            if ticket_id(repo, commit, name).is_none_or(|id| id == run) {
                found.push(name.to_string());
            }
        } else if ticket_id(repo, commit, name).as_deref() == Some(run) {
            found.push(name.to_string());
        }
    }
    Ok(found)
}

/// The folder of `run` under `.adlc/changes/` in the working tree at `top`. A folder named by
/// the run id comes first. Among readable folders with the run's code, only one whose
/// `ticket.json` holds the run id counts. `None` when the tree holds none or more than one.
pub fn in_worktree(top: &std::path::Path, run: &str) -> Option<String> {
    let changes = top.join(".adlc").join("changes");
    if valid(run) && changes.join(run).is_dir() {
        return Some(run.to_string());
    }
    let mut names: Vec<String> = std::fs::read_dir(&changes)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name != run && valid(name) && belongs(name, run))
        .filter(|name| changes.join(name).is_dir())
        .filter(|name| {
            std::fs::read(changes.join(name).join("ticket.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
                .is_some_and(|ticket| ticket["id"] == run)
        })
        .collect();
    names.sort();
    (names.len() == 1).then(|| names.remove(0))
}

/// The `id` in `ticket.json` of the folder `name` at `commit`, when it is readable.
pub(crate) fn ticket_id(repo: &std::path::Path, commit: &str, name: &str) -> Option<String> {
    let spec = format!("{commit}:.adlc/changes/{name}/ticket.json");
    let args = ["cat-file", "blob", spec.as_str()];
    let bytes =
        crate::memo::reuse_object_output(repo, &args, || crate::git::run(repo, &args, &[])).ok()?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    value.get("id")?.as_str().map(str::to_string)
}
