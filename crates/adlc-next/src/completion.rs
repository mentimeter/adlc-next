//! Shell completion candidates for `__complete`.
use crate::verbs::{self, Values};
use std::io::{self, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

/// `__complete` prints nothing when its answer is not ready within this time.
pub const BUDGET: Duration = Duration::from_millis(50);

/// `adlc-next __complete <words…>`: prints one candidate per line for the last word.
/// It never writes, never locks and never calls the network or a model. When the answer is
/// not ready within [`BUDGET`], it prints nothing. It always exits zero.
pub fn run(words: Vec<String>) -> i32 {
    let deadline = adlc_base::clock::now() + BUDGET;
    let (send, receive) = mpsc::channel();
    // The thread can outlive the budget; the process exits without waiting for it.
    std::thread::spawn(move || {
        let cwd = std::env::current_dir().unwrap_or_default();
        let _ = send.send(candidates(&words, &Disk { cwd: &cwd }));
    });
    let found = loop {
        let remaining = deadline.saturating_duration_since(adlc_base::clock::now());
        if remaining.is_zero() {
            break None;
        }
        match receive.recv_timeout(adlc_base::clock::poll_slice(remaining)) {
            Ok(found) => break Some(found),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break None,
        }
    };
    if let Some(found) = found {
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
            Values::Areas => adlc_core::conformance::AREAS
                .iter()
                .map(|area| area.to_string())
                .collect(),
            Values::SettingKeys => adlc_core::settings::keys(),
            // `settings unset <key>` takes no value.
            Values::SettingValues if before.iter().any(|word| word == "unset") => vec![],
            Values::SettingValues => previous
                .map(|key| adlc_core::settings::values_of(&key))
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
fn checkout_by_files(cwd: &Path) -> Option<adlc_core::git::Repo> {
    let top = adlc_core::git::checkout_top(cwd).ok()?;
    let (git_dir, common_dir) = adlc_core::launch_env::git_folders_by_files(&top).ok()?;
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
    Some(adlc_core::git::Repo {
        top,
        common_dir,
        branch,
    })
}

impl Sources for Disk<'_> {
    fn values(&self, values: Values, previous: Option<&str>) -> Vec<String> {
        if values == Values::DashboardRows {
            let list = adlc_core::dashboard::repos::configured_path();
            return adlc_core::dashboard::collect(self.cwd, list.as_deref(), false, now_millis())
                .map(|view| view.runs.iter().map(|row| row.n.to_string()).collect())
                .unwrap_or_default();
        }
        let Some(repo) =
            checkout_by_files(self.cwd).or_else(|| adlc_core::git::discover(self.cwd).ok())
        else {
            return vec![];
        };
        let run = || {
            repo.branch
                .as_deref()
                .and_then(|branch| adlc_core::state::find_run(&repo.common_dir, branch))
        };
        let steps = || {
            run()
                .and_then(|run| {
                    adlc_core::state::step_ids(&adlc_core::state::run_dir(
                        &repo.common_dir,
                        &run.run,
                    ))
                })
                .unwrap_or_default()
        };
        match values {
            Values::Runs => {
                let mut runs: Vec<String> =
                    std::fs::read_dir(adlc_core::state::runs_dir(&repo.common_dir))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .filter(|name| adlc_core::ids::is_ticket_id(name))
                        .collect();
                // Ids sort by creation time; show the newest first. A run with a readable
                // folder also offers that name.
                runs.sort_by(|a, b| b.cmp(a));
                runs.into_iter()
                    .flat_map(|id| {
                        let folder = adlc_core::state::folder_of(&repo.common_dir, &id);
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
    adlc_base::clock::now_ms()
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
            ["--step", "--test-report", "--description", "--triage-reply"]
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
        assert_eq!(complete(&["settings", ""]), ["set", "unset"]);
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
            .find(|key| !adlc_core::settings::values_of(key).is_empty())
            .expect("a setting with fixed values");
        // (verb, values offered after the key)
        for (verb, values) in [
            ("set", adlc_core::settings::values_of(with_values)),
            ("unset", vec![]),
        ] {
            assert_eq!(
                complete(&["settings", verb, with_values, ""]),
                values,
                "{verb}"
            );
        }
    }
}
