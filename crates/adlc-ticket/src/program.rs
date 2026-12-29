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
    /// The `PATH` of the person's login shell. `None` reads it with [`login_path`] the first
    /// time `path` misses a program; an empty value adds no folder.
    pub login: Option<OsString>,
}

/// A program that a lookup found.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub program: PathBuf,
    /// The `PATH` to run the program with, when only a folder of the login shell's `PATH`
    /// holds it: the process `PATH` and then those folders. `None` keeps the process `PATH`.
    pub path: Option<OsString>,
}

impl<'a> Lookup<'a> {
    pub fn from_env(top: &'a Path) -> Self {
        Self {
            top,
            path: std::env::var_os("PATH"),
            pathext: std::env::var_os("PATHEXT"),
            login: None,
        }
    }

    /// Only resolves the program. Check commands are never executed during planning.
    pub fn find(&self, command: &str) -> Result<PathBuf, String> {
        self.resolve(command).map(|found| found.program)
    }

    /// Resolves the program of `command` on the process `PATH`, then on the folders that only
    /// the login shell's `PATH` holds (contract §4, "Programs of checks"). The check runner
    /// and the plan rules use this one lookup.
    pub fn resolve(&self, command: &str) -> Result<Found, String> {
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
            return self
                .candidate(&candidate)
                .map(|program| Found {
                    program,
                    path: None,
                })
                .ok_or_else(|| format!("Program `{}` does not exist or is not executable. Fix the path from the repository root.", candidate.display()));
        }
        let folders: Vec<PathBuf> = self
            .path
            .iter()
            .flat_map(std::env::split_paths)
            .map(|dir| {
                if dir.is_absolute() {
                    dir
                } else {
                    self.top.join(dir)
                }
            })
            .collect();
        if let Some(program) = folders
            .iter()
            .find_map(|dir| self.candidate(&dir.join(program)))
        {
            return Ok(Found {
                program,
                path: None,
            });
        }
        let login = self.login.clone().or_else(login_path).unwrap_or_default();
        let top = std::fs::canonicalize(self.top).unwrap_or_else(|_| self.top.into());
        let extra: Vec<PathBuf> = std::env::split_paths(&login)
            .filter(|dir| {
                dir.is_absolute()
                    && !folders.contains(dir)
                    && !std::fs::canonicalize(dir).is_ok_and(|dir| dir.starts_with(&top))
            })
            .collect();
        if let Some(found) = extra
            .iter()
            .find_map(|dir| self.candidate(&dir.join(program)))
        {
            let path = std::env::join_paths(folders.iter().chain(&extra)).ok();
            return Ok(Found {
                program: found,
                path,
            });
        }
        let searched = folders
            .iter()
            .chain(&extra)
            .map(|dir| dir.display().to_string())
            .collect::<Vec<_>>();
        let searched = if searched.is_empty() {
            "no folder: PATH is empty".to_string()
        } else {
            searched.join(", ")
        };
        Err(format!(
            "Program `{program}` was not found on PATH or the login shell's PATH. Searched: {searched}. Install it or change the check command."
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

/// The variable that holds the login shell's `PATH` for ADLC. When it is set, ADLC
/// does not start the login shell; an empty value adds no folder.
pub const LOGIN_PATH_VARIABLE: &str = "ADLC_NEXT_LOGIN_PATH";

/// The longest time ADLC waits for the login shell to print its `PATH`.
#[cfg(unix)]
const LOGIN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The mark around the `PATH` that the login shell prints, so that text from its startup files
/// does not count.
#[cfg(unix)]
const LOGIN_MARK: &str = "__ADLC_NEXT_LOGIN_PATH__";

/// The `PATH` of the person's login shell, read once per process: [`LOGIN_PATH_VARIABLE`] when
/// it is set, else what `$SHELL -l -i -c` prints from the home folder within five seconds. With
/// a controlling terminal, the shell is not interactive (`-l -c`).
/// `None` when neither gives one, and on Windows.
pub fn login_path() -> Option<OsString> {
    static LOGIN: std::sync::OnceLock<Option<OsString>> = std::sync::OnceLock::new();
    LOGIN
        .get_or_init(|| match std::env::var_os(LOGIN_PATH_VARIABLE) {
            Some(path) => Some(path),
            None => read_login_path(),
        })
        .clone()
}

#[cfg(not(unix))]
fn read_login_path() -> Option<OsString> {
    None
}

/// The file names of the shells that ADLC starts for the login `PATH` when `/etc/shells`
/// does not list the shell.
#[cfg(unix)]
const LOGIN_SHELL_NAMES: [&str; 8] = ["sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh"];

/// The file that lists the login shells of the system.
#[cfg(unix)]
const SHELLS_FILE: &str = "/etc/shells";

/// The script that the login shell runs. It is a constant: no data from outside goes into it.
#[cfg(unix)]
const LOGIN_SCRIPT: &str = concat!(
    "printf '\\n",
    "__ADLC_NEXT_LOGIN_PATH__",
    "%s",
    "__ADLC_NEXT_LOGIN_PATH__",
    "\\n' \"$PATH\""
);

/// Whether ADLC can start `shell` for the login `PATH`: an absolute path to an executable
/// file that `listed` (the lines of `/etc/shells`) holds, or whose file name is in
/// [`LOGIN_SHELL_NAMES`].
#[cfg(unix)]
fn allowed_login_shell(shell: &Path, listed: Option<&str>) -> bool {
    if !shell.is_absolute() || !executable(shell) {
        return false;
    }
    let in_list = listed.is_some_and(|text| {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .any(|line| Path::new(line) == shell)
    });
    in_list
        || shell
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| LOGIN_SHELL_NAMES.contains(&name))
}

/// Starts the login shell that `SHELL` names and reads the `PATH` that it prints between two
/// marks.
#[cfg(unix)]
fn read_login_path() -> Option<OsString> {
    let shell = std::env::var_os("SHELL").map(PathBuf::from)?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_dir())
        .unwrap_or_else(|| PathBuf::from("/"));
    read_login_path_with(&shell, &home, LOGIN_TIMEOUT)
}

#[cfg(unix)]
fn read_login_path_with(
    shell: &Path,
    home: &Path,
    timeout: std::time::Duration,
) -> Option<OsString> {
    use std::io::Read;
    use std::os::unix::ffi::OsStringExt;
    use std::process::{Command, Stdio};
    // Only an allowed shell runs, and its script is a constant.
    let listed = std::fs::read_to_string(SHELLS_FILE).ok();
    if !allowed_login_shell(shell, listed.as_deref()) {
        return None;
    }
    // An interactive shell reads the same startup files as a terminal. With a controlling
    // terminal, it would take the terminal's foreground, so ADLC then starts a login shell
    // that is not interactive.
    let interactive = std::fs::File::open("/dev/tty").is_err();
    let flags: &[&str] = if interactive {
        &["-l", "-i", "-c"]
    } else {
        &["-l", "-c"]
    };
    let mut child = Command::new(shell)
        .args(flags)
        .arg(LOGIN_SCRIPT)
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::channel();
    // A startup file can leave a process that holds the output open, so the reader stops at
    // the closing mark and the wait has a limit.
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(read) = stdout.read(&mut chunk) {
            if read == 0 || out.len() > 1 << 20 {
                break;
            }
            out.extend_from_slice(&chunk[..read]);
            if out
                .windows(LOGIN_MARK.len())
                .filter(|window| *window == LOGIN_MARK.as_bytes())
                .count()
                >= 2
            {
                break;
            }
        }
        let _ = send.send(out);
    });
    // The wait reads the shared clock, so a test with a manual clock decides when it ends.
    let until = adlc_base::clock::now() + timeout;
    let out = loop {
        let remaining = until.saturating_duration_since(adlc_base::clock::now());
        if remaining.is_zero() {
            break None;
        }
        match receive.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
            Ok(out) => break Some(out),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    let out = out?;
    let text = out.split(|byte| *byte == b'\n').find_map(|line| {
        line.strip_prefix(LOGIN_MARK.as_bytes())?
            .strip_suffix(LOGIN_MARK.as_bytes())
            .map(<[u8]>::to_vec)
    })?;
    Some(OsString::from_vec(text))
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_login_path_is_the_marked_line_within_the_time_limit() {
        let scratch = adlc_conformance::fixture::Scratch::temp("login-path");
        let runs = "echo 'Using Node'\nfor last; do :; done\nexec /bin/sh -c \"$last\"\n";
        // Name, the fake shell's file name, its mode, whether SHELL is relative, its script,
        // the PATH that ADLC reads.
        for (name, file, mode, relative, script, expected) in [
            (
                "startup noise",
                "zsh",
                0o755,
                false,
                runs,
                Some("/opt/tools/bin:/usr/bin"),
            ),
            (
                "no mark",
                "bash",
                0o755,
                false,
                "echo /opt/tools/bin\n",
                None,
            ),
            (
                "a shell that hangs",
                "sh",
                0o755,
                false,
                ": > hang.ready\nexec /bin/sleep 30\n",
                None,
            ),
            ("a relative SHELL", "zsh", 0o755, true, runs, None),
            (
                "a file that is not executable",
                "zsh",
                0o644,
                false,
                runs,
                None,
            ),
            (
                "a name outside the allowlist",
                "python3",
                0o755,
                false,
                runs,
                None,
            ),
        ] {
            let folder = scratch.join(name.replace(' ', "-"));
            std::fs::create_dir_all(&folder).unwrap();
            let shell = folder.join(file);
            std::fs::write(
                &shell,
                format!("#!/bin/sh\nPATH=/opt/tools/bin:/usr/bin\n{script}"),
            )
            .unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(mode)).unwrap();
            let shell = if relative {
                PathBuf::from(name.replace(' ', "-")).join(file)
            } else {
                shell
            };
            // The time limit reads a manual clock. Only the shell that hangs gets it moved past
            // the limit, after it writes its ready file, so a busy machine cannot cut a shell
            // that is still starting.
            let limit = std::time::Duration::from_secs(2);
            let manual = adlc_base::clock::Manual::new();
            let _clock = manual.install();
            let ready = scratch.join("hang.ready");
            let _ = std::fs::remove_file(&ready);
            let helper = (name == "a shell that hangs").then(|| {
                let (manual, ready) = (manual.clone(), ready.clone());
                std::thread::spawn(move || {
                    let waited = std::time::Instant::now();
                    while !ready.exists() && waited.elapsed() < std::time::Duration::from_secs(10) {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    manual.advance(limit);
                })
            });
            let started = std::time::Instant::now();
            let got = read_login_path_with(&shell, &scratch, limit);
            if let Some(helper) = helper {
                helper.join().unwrap();
            }
            assert_eq!(got.as_deref(), expected.map(std::ffi::OsStr::new), "{name}");
            assert!(
                started.elapsed() < std::time::Duration::from_secs(20),
                "{name}"
            );
        }
    }
}
