//! Read the paths an unscoped commit would include without changing the index.

pub(crate) fn paths(root: &str, all: bool) -> Result<Vec<String>, String> {
    let mut paths = diff(root, true)?;
    if all {
        paths.extend(diff(root, false)?);
    }
    Ok(paths)
}

fn diff(root: &str, cached: bool) -> Result<Vec<String>, String> {
    let mut command = std::process::Command::new("git");
    command.args(["-C", root, "diff"]);
    if cached {
        command.arg("--cached");
    }
    let output = command
        .args([
            "--name-only",
            "--no-renames",
            "-z",
            "--ignore-submodules=none",
        ])
        .output()
        .map_err(|error| format!("Cannot read commit paths: {error}."))?;
    if !output.status.success() {
        return Err("Cannot read commit paths from git.".into());
    }
    decode(output.stdout)
}

fn decode(output: Vec<u8>) -> Result<Vec<String>, String> {
    let text = String::from_utf8(output)
        .map_err(|_| "Cannot read commit paths that are not UTF-8.".to_string())?;
    Ok(text
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn git_paths_require_utf8_and_use_nul_not_lines() {
        assert!(super::decode(vec![b'a', 0xff, 0]).is_err());
        assert_eq!(
            super::decode(b"a\nb.md\0c.md\0".to_vec()).unwrap(),
            ["a\nb.md", "c.md"]
        );
    }
}
