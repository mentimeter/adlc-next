//! Whether a changed path is inside the approved plan's `scope` (contract §6, "`base-proof`").
/// Whether `path` is planned: the run's own folder, or a file that a `scope` entry names. An
/// entry is a path, a folder or a glob; `.` names the whole repository.
pub fn planned(path: &str, scope: &[String], folder: &str) -> bool {
    if path.starts_with(&format!(".adlc/changes/{folder}/")) {
        return true;
    }
    scope.iter().any(|entry| {
        let entry = entry.trim().trim_start_matches("./");
        if entry.contains(['*', '?', '[', '{']) {
            return adlc_paths::glob::matches(entry, path);
        }
        let folder = entry.trim_end_matches('/');
        folder.is_empty()
            || folder == "."
            || path == folder
            || path
                .strip_prefix(folder)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}
