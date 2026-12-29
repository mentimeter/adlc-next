//! Shell completion scripts and their install for `doctor`.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

/// `adlc-next __complete` prints nothing when its answer is not ready within this time.
pub const COMPLETE_BUDGET: Duration = Duration::from_millis(50);

/// The `__complete` budget. A test build reads it from `ADLC_NEXT_TEST_LIMITS` (`complete`).
pub fn complete_budget() -> Duration {
    #[cfg(all(feature = "fixture-tables", debug_assertions))]
    {
        crate::test_limits::duration("complete", COMPLETE_BUDGET)
    }
    #[cfg(not(all(feature = "fixture-tables", debug_assertions)))]
    {
        COMPLETE_BUDGET
    }
}

/// The completion script for `shell`, or `None` for a shell without one.
pub fn script(shell: &str) -> Option<String> {
    let version = crate::build_info::current_version_line(false);
    let body = match shell {
        "bash" => BASH,
        "zsh" => ZSH,
        "fish" => FISH,
        _ => return None,
    };
    let header = format!(
        "# Shell completion for {version}.\n# Written by `adlc-next completion {shell}`. Run adlc-next doctor to update it.\n"
    );
    Some(match body.strip_prefix("#compdef adlc-next\n") {
        // zsh reads `#compdef` only on the first line.
        Some(rest) => format!("#compdef adlc-next\n{header}{rest}"),
        None => format!("{header}{body}"),
    })
}

const BASH: &str = r#"_adlc_next() {
    local IFS=$'\n'
    COMPREPLY=($(command adlc-next __complete "${COMP_WORDS[@]:1:COMP_CWORD}" 2>/dev/null))
}
complete -F _adlc_next adlc-next
"#;

const ZSH: &str = r#"#compdef adlc-next
_adlc-next() {
    local -a candidates
    candidates=("${(@f)$(command adlc-next __complete "${(@)words[2,CURRENT]}" 2>/dev/null)}")
    candidates=(${candidates:#})
    compadd -a candidates
}
if [ "$funcstack[1]" = "_adlc-next" ]; then
    _adlc-next "$@"
else
    compdef _adlc-next adlc-next
fi
"#;

const FISH: &str = r#"function __adlc_next_complete
    set -l words (commandline -opc)
    set -e words[1]
    command adlc-next __complete $words (commandline -ct) 2>/dev/null
end
complete -c adlc-next -f -a '(__adlc_next_complete)'
"#;

/// `adlc-next completion <shell>`: prints the script. Returns the exit code.
pub fn print_script(args: &[String]) -> Result<i32, String> {
    let shell = match args {
        [shell] => shell.as_str(),
        _ => return Err("completion needs one shell: zsh, bash or fish.".into()),
    };
    let text = script(shell).ok_or_else(|| {
        format!("`{shell}` has no completion script. Use adlc-next completion zsh, bash or fish.")
    })?;
    print!("{text}");
    Ok(0)
}

/// What `doctor` did with the completion script for the person's shell.
#[derive(Debug, PartialEq, Eq)]
pub enum Install {
    /// The script at this path is current.
    Current(PathBuf),
    /// Doctor wrote the script at this path.
    Written(PathBuf),
    /// Doctor could not install it: what is wrong and the fix.
    Missing(String, String),
}

impl Install {
    pub fn line(&self) -> String {
        match self {
            Install::Current(path) => format!("completion: ok ({})", path.display()),
            Install::Written(path) => format!("completion: installed ({})", path.display()),
            Install::Missing(why, fix) => format!("completion: missing ({why}). Fix: {fix}"),
        }
    }
}

/// The environment that [`install`] reads.
pub struct Home<'a> {
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// The folders on zsh's `fpath`, read from the person's interactive zsh.
    pub zsh_fpath: &'a dyn Fn() -> Result<Vec<PathBuf>, ZshFailure>,
}

/// How long doctor waits for an interactive zsh to print its `fpath`.
pub const ZSH_LIMIT: Duration = Duration::from_secs(3);

fn zsh_limit() -> Duration {
    #[cfg(all(feature = "fixture-tables", debug_assertions))]
    {
        crate::test_limits::duration("zsh", ZSH_LIMIT)
    }
    #[cfg(not(all(feature = "fixture-tables", debug_assertions)))]
    {
        ZSH_LIMIT
    }
}

/// Why [`zsh_fpath`] has no folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZshFailure {
    /// zsh did not start, or it exited with an error.
    NotStarted,
    /// zsh did not answer within [`ZSH_LIMIT`].
    TimedOut,
}

/// Writes the completion script for the shell that `SHELL` names into that shell's standard
/// per-user folder, when it is missing or differs from this binary's script. It writes no
/// other file and never edits a shell startup file.
pub fn install(home: &Home) -> Install {
    let env = |name: &str| (home.env)(name).filter(|value| !value.is_empty());
    let all = "adlc-next completion zsh|bash|fish";
    let Some(shell) = env("SHELL").and_then(|path| {
        Path::new(&path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    }) else {
        return Install::Missing(
            "SHELL is not set".into(),
            format!("set SHELL, or load the output of {all} in your shell"),
        );
    };
    let Some(user_home) = env("HOME").map(PathBuf::from) else {
        return Install::Missing(
            "HOME is not set".into(),
            format!("set HOME, or load the output of adlc-next completion {shell}"),
        );
    };
    let under = |variable: &str, fallback: &str| {
        env(variable)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| user_home.join(fallback))
    };
    // The folder the person's settings name, and the script's path below it.
    let (folder, script_path) = match shell.as_str() {
        "fish" => (
            under("XDG_CONFIG_HOME", ".config"),
            "fish/completions/adlc-next.fish",
        ),
        "bash" => match env("BASH_COMPLETION_USER_DIR").map(PathBuf::from) {
            Some(dir) if dir.is_absolute() => (dir, "completions/adlc-next"),
            _ => (
                under("XDG_DATA_HOME", ".local/share"),
                "bash-completion/completions/adlc-next",
            ),
        },
        "zsh" => {
            let fpath = match (home.zsh_fpath)() {
                Ok(fpath) => fpath,
                Err(ZshFailure::NotStarted) => {
                    return Install::Missing(
                        "cannot read fpath from zsh".into(),
                        "check that zsh is on PATH, then run adlc-next doctor again".into(),
                    );
                }
                Err(ZshFailure::TimedOut) => {
                    return Install::Missing(
                        format!(
                            "zsh did not answer within {} s; a slow shell start is the likely cause",
                            ZSH_LIMIT.as_secs()
                        ),
                        "run adlc-next doctor again".into(),
                    );
                }
            };
            match fpath
                .into_iter()
                .find(|dir| dir.is_absolute() && dir.starts_with(&user_home) && dir.is_dir())
            {
                Some(dir) => (dir, "_adlc-next"),
                None => {
                    let dir = user_home.join(".zfunc");
                    let written = write_if_changed(&dir.join("_adlc-next"), "zsh");
                    let why = match written {
                        Ok(_) => format!(
                            "zsh has no folder of yours on fpath; doctor wrote {}",
                            dir.join("_adlc-next").display()
                        ),
                        Err(error) => format!("zsh has no folder of yours on fpath ({error})"),
                    };
                    return Install::Missing(
                        why,
                        "add fpath=(~/.zfunc $fpath) before compinit in ~/.zshrc, then open a new shell".into(),
                    );
                }
            }
        }
        other => {
            return Install::Missing(
                format!("SHELL names {other}, which has no completion script"),
                format!("load the output of {all} in a supported shell"),
            );
        }
    };
    let target = folder.join(script_path);
    // Text only: ADLC writes `target`.
    let shown = crate::path_text::under(&folder, Path::new(script_path));
    match write_if_changed(&target, &shell) {
        Ok(true) => Install::Written(shown),
        Ok(false) => Install::Current(shown),
        Err(error) => Install::Missing(
            format!("cannot write {}: {error}", shown.display()),
            format!(
                "make {} writable",
                shown.parent().unwrap_or(&shown).display()
            ),
        ),
    }
}

/// Writes the script for `shell` to `target` unless it already holds it. Returns whether it wrote.
fn write_if_changed(target: &Path, shell: &str) -> io::Result<bool> {
    let text = script(shell).expect("supported shell");
    if std::fs::read_to_string(target).is_ok_and(|old| old == text) {
        return Ok(false);
    }
    let dir = target.parent().expect("script path has a folder");
    std::fs::create_dir_all(dir)?;
    adlc_evidence::write_atomic(target, text.as_bytes())?;
    Ok(true)
}

/// The folders on `fpath` in the person's interactive zsh. It fails with
/// [`ZshFailure::TimedOut`] when zsh did not answer within [`ZSH_LIMIT`].
pub fn zsh_fpath() -> Result<Vec<PathBuf>, ZshFailure> {
    let mut child = std::process::Command::new("zsh")
        .args(["-i", "-c", "print -rl -- $fpath"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| ZshFailure::NotStarted)?;
    let mut stdout = child.stdout.take().ok_or(ZshFailure::NotStarted)?;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = io::Read::read_to_string(&mut stdout, &mut text);
        let _ = send.send(text);
    });
    let deadline = adlc_base::clock::now() + zsh_limit();
    let text = loop {
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ZshFailure::TimedOut);
        }
        match receive.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
            Ok(text) => break text,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ZshFailure::TimedOut);
            }
        }
    };
    let status = child.wait().map_err(|_| ZshFailure::NotStarted)?;
    if !status.success() {
        return Err(ZshFailure::NotStarted);
    }
    Ok(text
        .lines()
        .filter(|line| line.starts_with('/'))
        .map(PathBuf::from)
        .collect())
}
