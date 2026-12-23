//! The trusted setup command (contract §12, "Repository `setup.command`"). A repository can
//! name a setup command, such as a dependency install, in `.adlc/config.json`. The core reads it
//! only from the run base, so a run cannot add or change it. It runs the command once for each
//! checkout, before the first step that runs the project's commands, so a missing install does
//! not stop the run.
use crate::git::Repo;
use crate::refusal::Refusal;
use crate::state::{self, RunState};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;

/// The steps that run the project's commands, before each of which the setup must have run.
const STEPS: &[&str] = &[
    "base-proof",
    "test-first",
    "build",
    "static-checks",
    "mutation",
];

/// The time limit of the setup command.
const TIMEOUT: Duration = Duration::from_secs(20 * 60);

/// The longest setup command that the core takes.
const COMMAND_LIMIT: usize = 1000;

/// The setup command of the config `config`, or `None` when it names none. A `setup` that is
/// not an object with one `command` of one line refuses `config`.
pub(crate) fn command(config: &Value) -> Result<Option<String>, Refusal> {
    let Some(section) = config.get("setup") else {
        return Ok(None);
    };
    let wrong = || {
        Refusal::new(
            "config",
            ".adlc/config.json: setup must be an object with one key, command: a command of one line, at most 1000 bytes.",
            "Fix setup in .adlc/config.json on the default branch, or remove it, then start a new run.",
        )
    };
    let object = section.as_object().ok_or_else(wrong)?;
    if object.keys().any(|key| key != "command") {
        return Err(wrong());
    }
    let command = object
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|command| {
            !command.is_empty()
                && command.len() <= COMMAND_LIMIT
                && !command.chars().any(char::is_control)
        })
        .ok_or_else(wrong)?;
    Ok(Some(command.to_owned()))
}

/// Runs the setup command of the run base before `step`, once for this checkout. Returns the
/// notice when it ran. A failed command refuses `setup`, and the next `done` runs it again.
pub(crate) fn ensure(repo: &Repo, st: &RunState, step: &str) -> Result<Option<String>, Refusal> {
    if !STEPS.contains(&step) {
        return Ok(None);
    }
    // A run base that the core cannot read names no setup: the step's own checks name the
    // problem.
    let Ok(base) = crate::signals::trusted_run_base(repo, st) else {
        return Ok(None);
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    ensure_at(&repo.top, &repo.common_dir, &dir, base.as_deref())
}

/// [`ensure`] for the checkout `top` and the run base `base`.
fn ensure_at(
    top: &Path,
    common_dir: &Path,
    run_dir: &Path,
    base: Option<&str>,
) -> Result<Option<String>, Refusal> {
    let Ok(Some(bytes)) = crate::signals::base_config(top, base) else {
        return Ok(None);
    };
    let config: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let Some(command) = command(&config)? else {
        return Ok(None);
    };
    let marker = marker(common_dir, top);
    let digest = format!("sha256:{}", adlc_evidence::sha256(command.as_bytes()));
    let done = std::fs::read(&marker)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .is_some_and(|saved| saved["command"] == digest.as_str());
    if done {
        return Ok(None);
    }
    let output = run_dir.join("output");
    let _ = std::fs::create_dir_all(&output);
    let limits = adlc_packs::command::Limits {
        id: "setup".into(),
        timeout: TIMEOUT,
        log: Some(output.join("setup.log")),
        ..Default::default()
    };
    let ran = adlc_packs::command::run(top, &command, &limits)
        .map_err(|error| Refusal::new("setup", error.message, error.next))?;
    if !ran.passed() {
        return Err(Refusal::new(
            "setup",
            format!(
                "The setup command `{command}` from .adlc/config.json on the run base failed ({:?}). Its log is output/setup.log in the run folder.\n{}",
                ran.exit,
                ran.tail.trim_end()
            ),
            "Read the log and fix what the setup command needs on this machine, then call done. The core runs it again.",
        ));
    }
    if let Some(folder) = marker.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let record = json!({"command": digest, "ranAt": crate::engine::now_millis()});
    std::fs::write(&marker, format!("{record}\n")).map_err(|error| {
        Refusal::new(
            "state-io",
            format!(
                "Cannot record the setup command in {}: {error}.",
                marker.display()
            ),
            "Make the folder writable, then call done.",
        )
    })?;
    let _ = state::append_log(
        run_dir,
        &json!({"ts": crate::engine::now_millis(), "event": "setup-ran", "by": "core", "command": digest}),
    );
    Ok(Some(format!(
        "The core ran the setup command `{command}` of .adlc/config.json once for this checkout."
    )))
}

/// The record that the setup command ran for the checkout `top`: one file for each checkout,
/// named by the SHA-256 of its path, under the clone's `adlc-next` folder.
fn marker(common_dir: &Path, top: &Path) -> std::path::PathBuf {
    let key = adlc_evidence::sha256(top.as_os_str().as_encoded_bytes());
    common_dir
        .join("adlc-next")
        .join("setup")
        .join(format!("{}.json", &key[..16]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{git, temp_repo};

    /// Commits `config` as `.adlc/config.json` and returns the commit.
    fn commit(top: &Path, config: &str) -> String {
        std::fs::create_dir_all(top.join(".adlc")).unwrap();
        std::fs::write(top.join(".adlc/config.json"), config).unwrap();
        git(top, &["add", "-A"]).unwrap();
        git(
            top,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic config",
            ],
        )
        .unwrap();
        git(top, &["rev-parse", "HEAD"]).unwrap().trim().to_owned()
    }

    #[test]
    fn the_setup_of_the_run_base_runs_once_for_each_checkout() {
        let setup = r#"{"setup":{"command":"git --version"}}"#;
        // (name, config at the run base, config after it, runs on the first and second call)
        let rows = [
            ("on the base", setup, None, [true, false]),
            ("only after the base", "{}", Some(setup), [false, false]),
            ("none", "{}", None, [false, false]),
        ];
        for (name, base, later, runs) in rows {
            let repo = temp_repo(&format!("trusted-setup-{}", name.replace(' ', "-")));
            let base = commit(&repo, base);
            if let Some(later) = later {
                commit(&repo, later);
            }
            let common = repo.join(".git");
            let run_dir = common.join("adlc-next/runs/T-1");
            std::fs::create_dir_all(&run_dir).unwrap();
            for (call, expected) in runs.into_iter().enumerate() {
                let ran = ensure_at(&repo, &common, &run_dir, Some(&base)).unwrap();
                assert_eq!(ran.is_some(), expected, "{name} #{call}");
            }
            let log = std::fs::read_to_string(run_dir.join("log.jsonl")).unwrap_or_default();
            assert_eq!(
                log.lines()
                    .filter(|line| line.contains("setup-ran"))
                    .count(),
                usize::from(runs[0]),
                "{name}: {log}"
            );
        }
    }

    #[test]
    fn a_failed_setup_refuses_and_runs_again() {
        let repo = temp_repo("trusted-setup-failed");
        let base = commit(&repo, r#"{"setup":{"command":"git no-such-git-verb"}}"#);
        let common = repo.join(".git");
        let run_dir = common.join("adlc-next/runs/T-1");
        std::fs::create_dir_all(&run_dir).unwrap();
        for _ in 0..2 {
            let refusal = ensure_at(&repo, &common, &run_dir, Some(&base)).unwrap_err();
            assert_eq!(refusal.code, "setup", "{}", refusal.message);
        }
    }

    #[test]
    fn only_one_setup_command_of_one_line_is_read() {
        // (config, the command, or None, or "refused")
        let rows = [
            (json!({}), Some(None)),
            (
                json!({"setup": {"command": "pnpm install"}}),
                Some(Some("pnpm install")),
            ),
            (json!({"setup": {"command": ""}}), None),
            (json!({"setup": {"command": "a\nb"}}), None),
            (json!({"setup": {"command": "x", "shell": true}}), None),
            (json!({"setup": "pnpm install"}), None),
        ];
        for (config, expected) in rows {
            let got = command(&config).ok();
            assert_eq!(
                got,
                expected.map(|command| command.map(str::to_owned)),
                "{config}"
            );
        }
    }
}
