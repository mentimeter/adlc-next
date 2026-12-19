//! Shell completion: the scripts that `completion` prints, the candidates that `__complete`
//! prints, and the install that `doctor` does.
//!
//! A script only forwards the words on the command line to `adlc-next __complete`. The binary
//! answers from the verb table in [`crate::verbs`] and from the run state, so completion always
//! matches the installed binary.

use crate::verbs::{self, Values};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// `__complete` prints nothing when its answer is not ready within this time.
pub const BUDGET: Duration = Duration::from_millis(50);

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

/// `adlc-next __complete <words…>`: prints one candidate per line for the last word.
/// It never writes, never locks and never calls the network or a model. When the answer is
/// not ready within [`BUDGET`], it prints nothing. It always exits zero.
pub fn run(words: Vec<String>) -> i32 {
    let started = Instant::now();
    let (send, receive) = mpsc::channel();
    // The thread can outlive the budget; the process exits without waiting for it.
    std::thread::spawn(move || {
        let cwd = std::env::current_dir().unwrap_or_default();
        let _ = send.send(candidates(&words, &Disk { cwd: &cwd }));
    });
    let left = BUDGET.saturating_sub(started.elapsed());
    if let Ok(found) = receive.recv_timeout(left) {
        let mut out = io::stdout().lock();
        for candidate in found {
            if writeln!(out, "{candidate}").is_err() {
                break;
            }
        }
        let _ = out.flush();
    }
    0
}

/// The answers that need the repository, the run state or the settings.
pub trait Sources {
    fn values(&self, values: Values, previous: Option<&str>) -> Vec<String>;
}

/// The candidates for the last of `words`, the words after `adlc-next`.
pub fn candidates(words: &[String], sources: &dyn Sources) -> Vec<String> {
    let Some((current, before)) = words.split_last() else {
        return candidates(&[String::new()], sources);
    };
    let mut found = match wanted(before, current) {
        Want::Nothing => vec![],
        Want::Words(words) => words,
        Want::Values(values, previous) => match values {
            Values::Free => vec![],
            Values::Fixed(list) => list.iter().map(|word| word.to_string()).collect(),
            Values::Areas => crate::conformance::AREAS
                .iter()
                .map(|area| area.to_string())
                .collect(),
            Values::SettingKeys => crate::settings::keys(),
            Values::SettingValues => previous
                .map(|key| crate::settings::values_of(&key))
                .unwrap_or_default(),
            other => sources.values(other, previous.as_deref()),
        },
    };
    found.retain(|candidate| candidate.starts_with(current.as_str()));
    let mut seen = std::collections::BTreeSet::new();
    found.retain(|candidate| seen.insert(candidate.clone()));
    found
}

enum Want {
    Nothing,
    Words(Vec<String>),
    Values(Values, Option<String>),
}

fn flag_names(flags: &[verbs::Flag]) -> Vec<String> {
    flags.iter().map(|flag| flag.name.to_string()).collect()
}

fn wanted(before: &[String], current: &str) -> Want {
    let mut i = 0;
    while i < before.len() {
        let Some(flag) = verbs::GLOBAL
            .iter()
            .find(|flag| flag.name == before[i] && flag.value.is_some())
        else {
            break;
        };
        if i + 1 == before.len() {
            return Want::Values(flag.value.expect("valued flag"), None);
        }
        i += 2;
    }
    if i == before.len() {
        if current.starts_with('-') {
            return Want::Words(flag_names(verbs::GLOBAL));
        }
        return Want::Words(
            verbs::VERBS
                .iter()
                .filter(|verb| !verb.hidden())
                .flat_map(|verb| std::iter::once(verb.name).chain(verb.aliases.iter().copied()))
                .map(str::to_string)
                .collect(),
        );
    }
    let Some(verb) = verbs::find(&before[i]).filter(|verb| !verb.hidden()) else {
        return Want::Nothing;
    };
    let mut positional: Vec<&String> = Vec::new();
    let mut words = before[i + 1..].iter();
    while let Some(word) = words.next() {
        match verb.flag(word) {
            Some(flag) if flag.value.is_some() => {
                if words.next().is_none() {
                    return Want::Values(flag.value.expect("valued flag"), None);
                }
            }
            Some(_) => {}
            None => positional.push(word),
        }
    }
    if current.starts_with('-') {
        return Want::Words(flag_names(verb.flags));
    }
    match verb.args.get(positional.len()) {
        Some(values) => Want::Values(*values, positional.last().map(|word| word.to_string())),
        // Owner flags wait for a typed `-`, as above. A flag that must come
        // before the free text is not offered once the text has started.
        None => Want::Words(
            verb.flags
                .iter()
                .filter(|flag| !flag.owner && !flag.before_text)
                .map(|flag| flag.name.to_string())
                .collect(),
        ),
    }
}

/// Reads the run state in the shared git folder, the settings and the dashboard rows.
struct Disk<'a> {
    cwd: &'a Path,
}

/// Read Git's checkout metadata directly so a Tab press does not have to wait for
/// two Git processes. Use Git for an unfamiliar layout or a non-branch symref.
fn checkout_by_files(cwd: &Path) -> Option<crate::git::Repo> {
    let top = crate::git::checkout_top(cwd).ok()?;
    let (git_dir, common_dir) = crate::launch_env::git_folders_by_files(&top).ok()?;
    if !common_dir.join("objects").is_dir() || !common_dir.join("refs").is_dir() {
        return None;
    }
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim_end();
    let branch = if adlc_evidence::object_id(head) {
        None
    } else {
        let branch = head.strip_prefix("ref: refs/heads/")?;
        if branch.is_empty() {
            return None;
        }
        Some(branch.to_owned())
    };
    Some(crate::git::Repo {
        top,
        common_dir,
        branch,
    })
}

impl Sources for Disk<'_> {
    fn values(&self, values: Values, previous: Option<&str>) -> Vec<String> {
        if values == Values::DashboardRows {
            let list = crate::dashboard::repos::configured_path();
            return crate::dashboard::collect(self.cwd, list.as_deref(), false, now_millis())
                .map(|view| view.runs.iter().map(|row| row.n.to_string()).collect())
                .unwrap_or_default();
        }
        let Some(repo) =
            checkout_by_files(self.cwd).or_else(|| crate::git::discover(self.cwd).ok())
        else {
            return vec![];
        };
        let run = || {
            repo.branch
                .as_deref()
                .and_then(|branch| crate::state::find_run(&repo.common_dir, branch))
        };
        let steps = || {
            run()
                .and_then(|run| {
                    crate::state::step_ids(&crate::state::run_dir(&repo.common_dir, &run.run))
                })
                .unwrap_or_default()
        };
        match values {
            Values::Runs => {
                let mut runs: Vec<String> =
                    std::fs::read_dir(crate::state::runs_dir(&repo.common_dir))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .filter(|name| crate::ids::is_ticket_id(name))
                        .collect();
                // Ids sort by creation time; show the newest first. A run with a readable
                // folder also offers that name.
                runs.sort_by(|a, b| b.cmp(a));
                runs.into_iter()
                    .flat_map(|id| {
                        let folder = crate::state::folder_of(&repo.common_dir, &id);
                        (folder != id).then_some(folder).into_iter().chain([id])
                    })
                    .collect()
            }
            Values::Steps => steps(),
            Values::Questions => run()
                .map(|run| run.questions.into_iter().map(|q| q.id).collect())
                .unwrap_or_default(),
            Values::QuestionOptions => run()
                .and_then(|run| {
                    run.questions
                        .into_iter()
                        .find(|question| Some(question.id.as_str()) == previous)
                })
                .map(|question| question.options)
                .unwrap_or_default(),
            Values::WhyTargets => {
                let mut targets: Vec<String> = adlc_signals::SignalId::ALL
                    .iter()
                    .map(|signal| signal.as_str().to_string())
                    .collect();
                targets.extend(steps());
                targets.extend(
                    adlc_review::reviewers::all()
                        .iter()
                        .map(|spec| format!("reviewer.{}", spec.id)),
                );
                targets
            }
            _ => vec![],
        }
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as u64)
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
    // Text only: the core writes `target`.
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
    let text = match receive.recv_timeout(ZSH_LIMIT) {
        Ok(text) => text,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ZshFailure::TimedOut);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake(Mutex<Vec<(Values, Option<String>)>>);

    impl Sources for Fake {
        fn values(&self, values: Values, previous: Option<&str>) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .push((values, previous.map(str::to_string)));
            match values {
                Values::Runs => vec!["T-2".into(), "T-1".into()],
                Values::Steps => vec!["plan".into(), "build".into()],
                Values::Questions => vec!["D1".into(), "D2".into()],
                Values::QuestionOptions if previous == Some("D1") => {
                    vec!["retry".into(), "stop".into()]
                }
                _ => vec![],
            }
        }
    }

    fn complete(line: &[&str]) -> Vec<String> {
        let words: Vec<String> = line.iter().map(|word| word.to_string()).collect();
        candidates(&words, &Fake(Mutex::new(vec![])))
    }

    #[test]
    fn values_follow_their_flag_or_position() {
        assert_eq!(complete(&["--run", ""]), ["T-2", "T-1"]);
        assert_eq!(complete(&["--run", "T-1", "do"]), ["done", "doctor"]);
        assert_eq!(complete(&["done", "--step", ""]), ["plan", "build"]);
        assert_eq!(
            complete(&["done", ""]),
            ["--step", "--test-report", "--description", "--judge-reply"]
        );
        assert_eq!(complete(&["answer", ""]), ["D1", "D2"]);
        assert_eq!(complete(&["answer", "D1", ""]), ["retry", "stop"]);
        assert_eq!(complete(&["answer", "D1", "--rep"]), ["--reply"]);
        assert_eq!(
            complete(&["answer", "D1", "--reply", "Keep it", ""]),
            ["retry", "stop"]
        );
        assert_eq!(
            complete(&["answer", "D1", "retry", ""]),
            Vec::<String>::new()
        );
        assert_eq!(
            complete(&["verify", "--mode", ""]),
            ["off", "warn", "enforce"]
        );
        assert_eq!(complete(&["dash", "--a"]), ["--all", "--ascii"]);
        assert_eq!(complete(&["completion", ""]), ["zsh", "bash", "fish"]);
        assert_eq!(complete(&["settings", ""]), ["set"]);
        assert_eq!(complete(&["conformance", "si"]), ["signing", "signals"]);
        assert_eq!(complete(&["stop", "--run", "T-2"]), ["T-2"]);
        assert!(complete(&["start", ""]).is_empty());
        assert!(complete(&["__complete", ""]).is_empty());
        assert!(complete(&["unknown", ""]).is_empty());
        assert!(complete(&[]).contains(&"start".to_string()));
    }

    #[test]
    fn setting_values_follow_their_key() {
        let keys = complete(&["settings", "set", ""]);
        assert!(!keys.is_empty());
        let with_values = keys
            .iter()
            .find(|key| !crate::settings::values_of(key).is_empty())
            .expect("a setting with fixed values");
        assert_eq!(
            complete(&["settings", "set", with_values, ""]),
            crate::settings::values_of(with_values)
        );
    }
}
