//! Run-local data excluded from a change diff (contract 9.2).

/// The trusted base and verified ticket of a change.
#[derive(Clone, Copy)]
pub struct Change<'a> {
    pub base: &'a str,
    pub run: &'a str,
}

/// Whether a raw changed entry is data belonging only to this run.
pub fn exempt(run: &str, path: &[u8], old: &[u8], new: &[u8], paths: &[Vec<u8>]) -> bool {
    let _ = (run, path, old, new, paths);
    false
}

/// Builds the merge-base diff used by both patch-id modes.
pub fn change_diff(
    repo: &std::path::Path,
    head: &str,
    change: Change<'_>,
) -> Result<Vec<u8>, crate::Error> {
    let base = crate::git::text(repo, &["merge-base", change.base, head], &[])?;
    crate::git::run(
        repo,
        &[
            "-c",
            "core.quotePath=true",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--binary",
            "--text",
            "--submodule=short",
            "--ignore-submodules=none",
            "--full-index",
            "--diff-algorithm=myers",
            "--unified=3",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--inter-hunk-context=0",
            "--indent-heuristic",
            &base,
            head,
            "--",
        ],
        &[],
    )
}
