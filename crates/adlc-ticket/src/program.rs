use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    /// A valid NAME= prefix appeared entirely outside quotes.
    pub assignment_ok: bool,
    /// No part of the word was quoted, including empty quoted parts.
    pub unquoted: bool,
}

/// Split literal shell words without running a shell or performing expansions.
pub fn words(command: &str) -> Result<Vec<Word>, String> {
    let mut words = Vec::new();
    let mut text = String::new();
    let mut quote = None;
    let mut started = false;
    let mut unquoted = true;
    let mut assignment_ok = true;
    let mut saw_equals = false;
    for character in command.chars() {
        let refused = matches!(character, '\n' | '\r')
            || match quote {
                Some('\'') => false,
                Some('"') => matches!(character, '$' | '`' | '\\'),
                _ => "|&;<>()$`\\*?~".contains(character),
            };
        if refused {
            return Err(format!(
                "Command contains shell character {character:?}; no command was run. Quoted arguments are fine; put pipes, redirects, ;, && and $ in a repository script."
            ));
        }
        if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            } else {
                text.push(character);
            }
            continue;
        }
        match character {
            ' ' | '\t' => {
                if started {
                    words.push(Word {
                        assignment_ok: assignment_ok && assignment(&text),
                        text: std::mem::take(&mut text),
                        unquoted,
                    });
                    started = false;
                    unquoted = true;
                    assignment_ok = true;
                    saw_equals = false;
                }
            }
            '\'' | '"' => {
                quote = Some(character);
                started = true;
                unquoted = false;
                if !saw_equals {
                    assignment_ok = false;
                }
            }
            '#' if !started => {
                return Err("A command word cannot start with #; no command was run. Quote the argument or put the command in a repository script.".into());
            }
            _ => {
                started = true;
                saw_equals |= character == '=';
                text.push(character);
            }
        }
    }
    if let Some(quote) = quote {
        return Err(format!(
            "Command has an unclosed {quote} quote; no command was run."
        ));
    }
    if started {
        words.push(Word {
            assignment_ok: assignment_ok && assignment(&text),
            text,
            unquoted,
        });
    }
    Ok(words)
}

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
        let words = words(command)?;
        let program = words
            .iter()
            .find(|word| !word.assignment_ok)
            .map(|word| word.text.as_str())
            .filter(|program| !program.is_empty())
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

    #[cfg(not(windows))]
    fn candidate(&self, path: &Path) -> Option<PathBuf> {
        executable(path).then(|| path.into())
    }

    /// Windows starts only files with a PATHEXT extension. A package manager installs an
    /// extensionless Unix script next to its `.cmd` shim, so the shim wins over that script.
    #[cfg(windows)]
    fn candidate(&self, path: &Path) -> Option<PathBuf> {
        let extensions = self
            .pathext
            .clone()
            .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
        let extensions: Vec<String> = extensions
            .to_string_lossy()
            .split(';')
            .filter(|e| !e.is_empty())
            .map(str::to_owned)
            .collect();
        let listed = path.extension().is_some_and(|found| {
            extensions.iter().any(|extension| {
                extension
                    .strip_prefix('.')
                    .is_some_and(|extension| found.eq_ignore_ascii_case(extension))
            })
        });
        if listed && executable(path) {
            return Some(path.into());
        }
        for extension in &extensions {
            let mut name = path.as_os_str().to_os_string();
            name.push(extension);
            let candidate = PathBuf::from(name);
            if executable(&candidate) {
                return Some(candidate);
            }
        }
        // No PATHEXT form exists: keep the file as named.
        executable(path).then(|| path.into())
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
