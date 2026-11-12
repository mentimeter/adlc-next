use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub struct Lookup<'a> {
    pub top: &'a Path,
    pub path: Option<OsString>,
    pub pathext: Option<OsString>,
}
impl<'a> Lookup<'a> {
    pub fn from_env(top: &'a Path) -> Self {
        Self {
            top,
            path: std::env::var_os("PATH"),
            pathext: std::env::var_os("PATHEXT"),
        }
    }

    /// Only resolves the program. Check commands are never executed during planning.
    pub fn find(&self, command: &str) -> Result<PathBuf, String> {
        let program = command
            .split_whitespace()
            .find(|word| !assignment(word))
            .ok_or("The check has no program. Add a program after any NAME=value words.")?;
        if program.contains(['/', '\\']) {
            #[cfg(windows)]
            let program = program.replace('/', "\\");
            let candidate = self.top.join(program);
            return self.candidate(&candidate).ok_or_else(|| format!("Program `{}` does not exist or is not executable. Fix the path from the repository root.", candidate.display()));
        }
        if let Some(path) = &self.path {
            for dir in std::env::split_paths(path) {
                let dir = if dir.is_absolute() {
                    dir
                } else {
                    self.top.join(dir)
                };
                if let Some(candidate) = self.candidate(&dir.join(program)) {
                    return Ok(candidate);
                }
            }
        }
        Err(format!(
            "Program `{program}` was not found on PATH. Install it or change the check command."
        ))
    }

    fn candidate(&self, path: &Path) -> Option<PathBuf> {
        if executable(path) {
            return Some(path.into());
        }
        #[cfg(windows)]
        {
            let extensions = self
                .pathext
                .clone()
                .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
            for extension in extensions
                .to_string_lossy()
                .split(';')
                .filter(|e| !e.is_empty())
            {
                let mut name = path.as_os_str().to_os_string();
                name.push(extension);
                let candidate = PathBuf::from(name);
                if executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
        None
    }
}

fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .chars()
                .enumerate()
                .all(|(i, c)| c == '_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
    })
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}
