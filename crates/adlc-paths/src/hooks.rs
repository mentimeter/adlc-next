use std::path::Path;

/// These failures establish that git cannot run repository hooks.
fn no_repository(root: &str, stderr: &[u8]) -> bool {
    let stderr = String::from_utf8_lossy(stderr);
    Path::new(root).try_exists().is_ok_and(|exists| !exists)
        || stderr.contains("not a git repository")
        || stderr.contains("invalid gitfile format")
}

/// Config-defined hooks are not disabled by core.hooksPath.
pub(crate) fn config_hooks_would_run(root: &str) -> Result<bool, String> {
    let output = std::process::Command::new("git")
        .args(["-C", root, "config", "--get-regexp", r"^hook\..*\.command$"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| format!("Cannot read git config hooks: {error}."))?;
    if !output.stdout.is_empty() {
        return Ok(true);
    }
    if output.status.success()
        || output.status.code() == Some(1) && output.stderr.is_empty()
        || no_repository(root, &output.stderr)
    {
        return Ok(false);
    }
    Err("Cannot read git config hooks.".into())
}

/// Inspect the hooks directory git would use, including core.hooksPath.
pub(crate) fn hooks_would_run(root: &str) -> Result<bool, String> {
    let output = std::process::Command::new("git")
        .args(["-C", root, "rev-parse", "--git-path", "hooks"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| format!("Cannot find the git hooks folder: {error}."))?;
    if !output.status.success() {
        return if no_repository(root, &output.stderr) {
            Ok(false)
        } else {
            Err("Cannot find the git hooks folder.".into())
        };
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

/// One hook that git would run, as an owner confirmation shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    /// The hook file path, or the git config key and command.
    pub label: String,
    /// The file bytes, or the config line. A change to it makes a confirmation stale.
    pub content: Vec<u8>,
}

/// Every hook that git would run for a commit in `root`: the entries of the hooks
/// folder that do not end in `.sample`, then the config-defined hooks.
pub fn list(root: &str) -> Result<Vec<Hook>, String> {
    let mut hooks = Vec::new();
    let output = std::process::Command::new("git")
        .args(["-C", root, "rev-parse", "--git-path", "hooks"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| format!("Cannot find the git hooks folder: {error}."))?;
    if !output.status.success() {
        return Err("Cannot find the git hooks folder.".into());
    }
    let folder = std::str::from_utf8(&output.stdout)
        .map_err(|_| "Cannot read the git hooks folder path as UTF-8.".to_string())?
        .trim_end_matches(['\r', '\n']);
    if folder.is_empty() {
        return Err("Cannot find the git hooks folder.".into());
    }
    let folder = Path::new(root).join(folder);
    match std::fs::read_dir(&folder) {
        Ok(entries) => {
            for entry in entries {
                let entry =
                    entry.map_err(|error| format!("Cannot read a git hook entry: {error}."))?;
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".sample") {
                    continue;
                }
                let path = entry.path();
                let content = std::fs::read(&path).map_err(|error| {
                    format!("Cannot read the git hook {}: {error}.", path.display())
                })?;
                let label = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                hooks.push(Hook {
                    label: format!("Hook file: {label}"),
                    content,
                });
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("Cannot read the git hooks folder: {error}.")),
    }
    hooks.sort_by(|a, b| a.label.cmp(&b.label));
    let output = std::process::Command::new("git")
        .args(["-C", root, "config", "--get-regexp", r"^hook\..*\.command$"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| format!("Cannot read git config hooks: {error}."))?;
    let none = output.status.code() == Some(1) && output.stderr.is_empty();
    if !output.status.success() && !none {
        return Err("Cannot read git config hooks.".into());
    }
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if line.is_empty() {
            continue;
        }
        hooks.push(Hook {
            label: format!("Git config: {line}"),
            content: line.as_bytes().to_vec(),
        });
    }
    Ok(hooks)
}

#[cfg(test)]
mod tests {
    use super::hooks_would_run;

    #[test]
    fn unknown_rev_parse_failure_fails_closed() {
        let scratch = adlc_conformance::fixture::Scratch::temp("hooks-bad-config");
        let output = adlc_conformance::test_env::git()
            .arg("init")
            .arg("--quiet")
            .arg("--initial-branch=master")
            .arg(&scratch.path)
            .output()
            .unwrap();
        assert!(output.status.success());
        std::fs::write(scratch.path.join(".git/config"), "[broken\n").unwrap();
        assert!(hooks_would_run(scratch.path.to_str().unwrap()).is_err());
    }
}
