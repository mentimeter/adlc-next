//! Core-owned planning question and recovery for older test-first runs.
use crate::{
    git::Repo,
    init,
    refusal::Refusal,
    state::{self, Answer, AnswerBy, Question, RunState, WaitingFor},
};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) const QUESTION: &str = "test-command";
pub(crate) const CONFIG: &str = adlc_paths::decide::TEST_CONFIG_PATH;

pub(crate) fn question(
    repo: &Repo,
    st: &RunState,
    steps: &[String],
) -> Result<Option<Question>, Refusal> {
    if !steps
        .iter()
        .any(|s| matches!(s.as_str(), "test-first" | "base-proof"))
    {
        return Ok(None);
    }
    let ticket = adlc_ticket::ticket::load(
        &repo
            .top
            .join(format!(".adlc/changes/{}/ticket.json", st.folder())),
        &st.run,
    )
    .map_err(crate::planning::problems)?;
    let files = ticket["scope"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|path| path.as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    // Invalid settings are not a missing command; keep their normal refusals.
    if !matches!(
        adlc_packs::config::select_test_command(
            &repo.top,
            adlc_packs::config::At::Worktree,
            &files
        ),
        Ok(None)
    ) {
        return Ok(None);
    }
    let options = init::test_suggestions(&repo.top);
    Ok(Some(Question {
        id: QUESTION.into(),
        text: "This repository has no test command for adlc-next. Which command runs its tests?"
            .into(),
        recommended: (options.len() == 1).then(|| options[0].clone()),
        options,
        reason: None,
        ..Default::default()
    }))
}

pub(crate) fn valid_answer(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

pub(crate) fn validate_answer(text: &str) -> Result<(), Refusal> {
    if valid_answer(text) {
        return Ok(());
    }
    Err(Refusal::new(
        "not-an-answer",
        "The test command must be a nonempty single line with no control characters.",
        "Ask for the command again and submit it with answer test-command. The question stays open.",
    ))
}

const CLEAN_NEXT: &str =
    "Review the changes to .adlc/config.json and have the owner commit or remove them, then retry.";

fn clean_head(repo: &Repo, step: &str) -> Result<String, Refusal> {
    crate::statements::require_clean_under(repo, step, CONFIG, CLEAN_NEXT)?;
    let head = crate::statements::head(repo)?;
    // The normal clean-tree check skips ignored untracked files.
    if init::real_config_path(&repo.top)?
        && crate::signals::base_config(&repo.top, Some(&head))?.is_none()
    {
        return Err(Refusal::new(
            "uncommitted-changes",
            "The working copy of .adlc/config.json is not committed.",
            CLEAN_NEXT,
        ));
    }
    Ok(head)
}

pub(crate) fn answer(repo: &Repo, st: &mut RunState, text: &str) -> Result<(), Refusal> {
    let text = text.trim();
    validate_answer(text)?;
    if repo.branch.is_none() || repo.branch != st.branch {
        return Err(Refusal::new(
            "wrong-branch",
            "The test command must be committed on the run branch.",
            "Return to the run's checkout and answer the question again.",
        ));
    }
    clean_head(repo, "plan")?;
    let git = || {
        adlc_evidence::git_publish_command(&repo.top)
            .map_err(|e| Refusal::new("test-command-write", e.message, e.next))
    };
    // Resolve the trusted Git command before changing the checkout.
    let mut add = git()?;
    let mut commit = git()?;
    init::write_test_command(&repo.top, text)?;
    for (verb, command) in [
        (
            "stage",
            add.args(["--literal-pathspecs", "add", "--", CONFIG]),
        ),
        (
            "commit",
            commit.args([
                "--literal-pathspecs",
                "commit",
                "--no-verify",
                "-m",
                "chore(adlc): set test.command",
                "--",
                CONFIG,
            ]),
        ),
    ] {
        let failed = |error: &str| {
            Refusal::new(
                "test-command-write",
                format!("Cannot {verb} {CONFIG}: {error}"),
                "Fix the Git error, restore only .adlc/config.json to HEAD (index and working tree), then answer again.",
            )
        };
        let output = {
            let _refs = adlc_evidence::git_runs(command);
            command.output()
        }
        .map_err(|e| failed(&e.to_string()))?;
        if !output.status.success() {
            return Err(failed(String::from_utf8_lossy(&output.stderr).trim()));
        }
    }
    let commit = crate::statements::head(repo)?;
    st.test_command_commit = Some(commit.clone());
    // The state is authoritative if a later log write fails.
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let _ = state::append_log(
        &dir,
        &json!({"ts":crate::engine::now_millis(),"event":"test-command-committed","commit":commit}),
    );
    Ok(())
}

pub(crate) fn committed_command(top: &Path, commit: &str) -> Result<Option<String>, Refusal> {
    let Some(bytes) = crate::signals::base_config(top, Some(commit))? else {
        return Ok(None);
    };
    // A changed config selects the default even if a scope covers the code.
    adlc_packs::config::test_commands_from(std::str::from_utf8(&bytes).map_err(|_| {
        Refusal::new(
            "test-command-config",
            "The committed config is not UTF-8.",
            CLEAN_NEXT,
        )
    })?)
    .map(|commands| commands.into_iter().next())
    .map_err(|e| Refusal::new("test-command-config", e.message, e.next))
}

pub(crate) fn pending(st: &RunState) -> bool {
    st.questions.iter().any(|q| q.id == QUESTION)
}

pub(crate) fn answered(st: &RunState) -> bool {
    st.answers.iter().any(|a| a.question == QUESTION)
}

pub(crate) fn persist(repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    state::save_atomic(&dir, st).map_err(|e| {
        Refusal::new(
            "state-io",
            format!("Cannot save the test-command answer: {e}."),
            "Make the run folder writable, then call next to recover the committed command.",
        )
    })
}

/// A committed command wins over a pending reply, even after a failed state save.
pub(crate) fn recover(repo: &Repo, st: &mut RunState) -> Result<bool, Refusal> {
    if !pending(st) || repo.branch != st.branch {
        return Ok(false);
    }
    let head = crate::statements::head(repo)?;
    let Some(text) = committed_command(&repo.top, &head)? else {
        return Ok(false);
    };
    // Walk just the config history on this branch. The last configured snapshot
    // before a missing one introduced the currently configured command.
    if let Ok(mut git) = adlc_evidence::git_read_command(&repo.top)
        && let Ok(output) = git
            .args(["log", "--first-parent", "--format=%H", &head, "--", CONFIG])
            .output()
        && output.status.success()
    {
        for commit in String::from_utf8_lossy(&output.stdout).lines() {
            if !committed_command(&repo.top, commit).is_ok_and(|command| command.is_some()) {
                break;
            }
            st.test_command_commit = Some(commit.into());
        }
    }
    st.answers.push(Answer {
        reply: None,
        question: QUESTION.into(),
        text,
        by: AnswerBy::Owner,
        at: crate::engine::now_millis(),
    });
    st.questions.retain(|q| q.id != QUESTION);
    st.counted_refusal = None;
    if st.questions.is_empty() {
        st.waiting_for = WaitingFor::Agent;
    }
    persist(repo, st)?;
    Ok(true)
}

pub(crate) fn notice(repo: &Repo, st: &RunState) -> Result<String, Refusal> {
    if !answered(st) {
        return Ok(String::new());
    }
    let head = crate::statements::head(repo)?;
    let command = committed_command(&repo.top, &head)?.ok_or_else(|| {
        Refusal::new(
            "test-command-config",
            "The committed test command is missing.",
            "Set test.command in .adlc/config.json, commit it on the run branch, then call next.",
        )
    })?;
    Ok(format!("\n\nTest command: {}", code_span(&command)))
}

fn code_span(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    if longest > 0 || text.starts_with(' ') || text.ends_with(' ') {
        format!("{fence} {text} {fence}")
    } else {
        format!("{fence}{text}{fence}")
    }
}

pub(crate) fn missing(message: &str) -> bool {
    message == adlc_packs::config::MISSING_TEST_COMMAND
}

fn freeze_base(repo: &Repo, st: &RunState) -> Result<String, Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    adlc_packs::changes::base(&dir).map_err(|e| Refusal::new("not-ready", e.message, e.next))
}

fn freeze_base_config(repo: &Repo, base: &str) -> Result<Option<Vec<u8>>, Refusal> {
    let empty = adlc_packs::changes::empty_tree(&repo.top)
        .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
    crate::signals::base_config(&repo.top, (base != empty).then_some(base))
}

pub(crate) fn repair_text(repo: &Repo, st: &RunState) -> String {
    let suggestions = init::test_suggestions(&repo.top);
    let detected = match suggestions.as_slice() {
        [command] => command.as_str(),
        _ => "…",
    };
    let fix = format!(
        "{} to {CONFIG}",
        code_span(&format!("\"test\":{}", json!({"command":detected})))
    );
    let missing_at_base = freeze_base(repo, st)
        .and_then(|base| freeze_base_config(repo, &base))
        .is_ok_and(|config| config.is_none());
    let use_init = missing_at_base
        && suggestions.len() == 1
        && matches!(init::real_config_path(&repo.top), Ok(false));
    let action = if use_init {
        format!(
            "Ask the owner to run `adlc-next init` to write the detected command ({}), or add {fix}",
            code_span(detected)
        )
    } else {
        format!("Add {fix}")
    };
    let mut text = format!(
        "{} {action}. Commit only that file, then call done test-first.",
        adlc_packs::config::MISSING_TEST_COMMAND
    );
    if use_init {
        text.push_str(" If init adds other settings or changes .gitignore, keep only the test command change.");
    }
    text
}

pub(crate) fn repairing(repo: &Repo, st: &RunState) -> bool {
    repo.branch == st.branch
        && (st.questions.iter().any(is_legacy_handover)
            || crate::statements::head(repo)
                .is_ok_and(|head| matches!(committed_command(&repo.top, &head), Ok(None))))
}

pub(crate) fn require_clean_for_approval(repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    if answered(st) {
        crate::retroactive::local::check_moved(repo, st)?;
        // adlc-lint-ignore run-data-reference -- The test command reads the run's plan files.
        let prefix = format!(".adlc/changes/{}/", st.folder());
        let plan_files = ["ticket.json", "spec.md", "questions.json", "practices.json"];
        let ignore = |path: &str| {
            path.strip_prefix(&prefix)
                .is_some_and(|name| !name.contains('/') && plan_files.contains(&name))
        };
        crate::statements::clean_head_ignoring(repo, "plan-approval", &ignore)?;
    }
    Ok(())
}

/// A test-first handover for a missing test command, in the current or the
/// earlier question text.
pub(crate) fn is_legacy_handover(q: &Question) -> bool {
    q.id == "handover-test-first"
        && (crate::engine::handover::lists_problem(
            &q.text,
            adlc_packs::config::MISSING_TEST_COMMAND,
        ) || q.text.contains(&format!(
            "The last problem: {}\n",
            adlc_packs::config::MISSING_TEST_COMMAND
        )))
}

pub(crate) fn repair_config_writable(top: &Path) -> bool {
    if init::real_config_path(top).is_err() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if std::fs::symlink_metadata(top.join(CONFIG)).is_ok_and(|m| m.nlink() != 1) {
            return false;
        }
    }
    true
}

pub(crate) fn verify_repair(repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    if !st.test_command_recovery && answered(st) {
        return Ok(());
    }
    let base = freeze_base(repo, st)?;
    let old = freeze_base_config(repo, &base)?;
    if !st.test_command_recovery
        && old.as_deref().is_some_and(|bytes| {
            !std::str::from_utf8(bytes)
                .is_ok_and(|text| matches!(adlc_packs::config::test_commands_from(text), Ok(commands) if commands.is_empty()))
        })
    {
        return Ok(());
    }
    let head = clean_head(repo, "test-first")?;
    let new = crate::signals::base_config(&repo.top, Some(&head))?;
    let diff = adlc_signals::diff_between_matching(&repo.top, &base, &head, |path| path == CONFIG)
        .map_err(|e| {
            Refusal::new(
                "not-ready",
                format!("Cannot read the test config diff: {e}."),
                "Restore the run's base and retry done test-first.",
            )
        })?;
    if diff.files.is_empty() {
        return Ok(());
    }
    let object = |bytes: Option<&[u8]>| {
        serde_json::from_slice::<Value>(bytes.unwrap_or(b"{}"))
            .ok()
            .and_then(|value| value.as_object().cloned())
    };
    if diff
        .files
        .iter()
        .all(|file| !file.mode_changed && !file.symlink_changed)
        && let (Some(mut old), Some(mut new)) = (object(old.as_deref()), object(new.as_deref()))
        && old
            .remove("test")
            .is_none_or(|test| test == json!({}) || test == json!({"command":null}))
        && new.remove("test").is_some_and(|test| {
            test.as_object().is_some_and(|test| test.len() == 1)
                && test["command"].as_str().is_some_and(valid_answer)
        })
        && old == new
    {
        return Ok(());
    }
    Err(Refusal::new(
        "not-ready",
        "The test-first recovery changed more than test.command since the run base.",
        "Restore the other .adlc/config.json settings from the run's base, commit only the test command fix, then call done test-first.",
    ))
}

/// Permit only valid test-setting changes in an retroactive branch's
/// otherwise plan-only history. Inspect every commit, not just the final diff.
pub(crate) fn planning_config_history(repo: &Repo, st: &RunState, head: &str) -> bool {
    if !pending(st) && !answered(st) {
        return false;
    }
    let Ok(mut git) = adlc_evidence::git_read_command(&repo.top) else {
        return false;
    };
    let Ok(output) = git
        .args([
            "log",
            "--full-history",
            "--format=%H %P",
            &format!("{head}..HEAD"),
            "--",
            CONFIG,
        ])
        .output()
    else {
        return false;
    };
    output.status.success()
        && String::from_utf8_lossy(&output.stdout).lines().all(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            let [commit, parent] = fields.as_slice() else {
                return false;
            };
            let read = |id| {
                let bytes = crate::signals::base_config(&repo.top, Some(id)).ok()?;
                let mut value: Value =
                    serde_json::from_slice(bytes.as_deref().unwrap_or(b"{}")).ok()?;
                value.as_object_mut()?.remove("test");
                Some(value)
            };
            committed_command(&repo.top, commit).is_ok_and(|command| command.is_some())
                && read(commit)
                    .zip(read(parent))
                    .is_some_and(|(new, old)| new == old)
                && adlc_signals::diff_between_matching(&repo.top, parent, commit, |path| {
                    path == CONFIG
                })
                .is_ok_and(|diff| {
                    diff.files
                        .iter()
                        .all(|file| !file.mode_changed && !file.symlink_changed)
                })
        })
}
