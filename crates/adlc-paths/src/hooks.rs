use std::path::Path;

/// Inspect the hooks directory git would use, including core.hooksPath.
pub(crate) fn hooks_would_run(root: &str) -> Result<bool, String> {
    let output = std::process::Command::new("git")
        .args(["-C", root, "rev-parse", "--git-path", "hooks"])
        .output()
        .map_err(|error| format!("Cannot find the git hooks folder: {error}."))?;
    if !output.status.success() {
        // Git cannot run repository hooks when it cannot read the repository.
        return Ok(false);
    }
    let folder = std::str::from_utf8(&output.stdout)
        .map_err(|_| "Cannot read the git hooks folder path as UTF-8.".to_string())?
        .trim_end_matches(['\r', '\n']);
    if folder.is_empty() {
        return Err("Cannot find the git hooks folder.".into());
    }
    let folder = Path::new(root).join(folder);
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("Cannot read the git hooks folder: {error}.")),
    };
    for entry in entries {
        let entry = entry.map_err(|error| format!("Cannot read a git hook entry: {error}."))?;
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(".sample"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
