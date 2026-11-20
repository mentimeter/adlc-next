//! Core-owned planning question and recovery for older test-first runs.
use crate::{
    git::Repo,
    init,
    refusal::Refusal,
    state::{self, Question, RunState},
};
use serde_json::{Value, json};
use std::path::Path;

pub(crate) const QUESTION: &str = "test-command";
pub(crate) const CONFIG: &str = ".adlc/config.json";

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
            .join(format!(".adlc/changes/{}/ticket.json", st.run)),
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
        adlc_packs::config::select_test_command(&repo.top, &files),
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
    }))
}

pub(crate) fn valid_answer(text: &str) -> bool {
    !text.trim().is_empty()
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
        let output = command.output().map_err(|e| failed(&e.to_string()))?;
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

pub(crate) fn notice(st: &RunState) -> String {
    let Some(answer) = st.test_command_commit.as_ref().and_then(|_| {
        st.answers
            .iter()
            .rev()
            .find(|answer| answer.question == QUESTION)
    }) else {
        return String::new();
    };
    format!("\n\nTest command: {}", code_span(&answer.text))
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

pub(crate) fn repair_text(top: &Path) -> String {
    let suggestions = init::test_suggestions(top);
    let fix = format!("`\"test\":{{\"command\":\"…\"}}` to {CONFIG}");
    let action = match suggestions.as_slice() {
        [command] => format!(
            "Run `adlc-next init` to write the detected command ({}), or add {fix}",
            code_span(command)
        ),
        _ => format!("Add {fix}"),
    };
    let mut text = format!(
        "{} {action}. Commit only that file, then call done test-first.",
        adlc_packs::config::MISSING_TEST_COMMAND
    );
    if suggestions.len() == 1 {
        text.push_str(" If init adds other settings or changes .gitignore, keep only the test command change.");
    }
    text
}

pub(crate) fn is_legacy_handover(q: &Question) -> bool {
    q.id == "handover-test-first"
        && q.text.contains(&format!(
            "The last problem: {}\n",
            adlc_packs::config::MISSING_TEST_COMMAND
        ))
}

pub(crate) fn repair_paths(top: &Path) -> Vec<String> {
    if init::real_config_path(top).is_err() {
        return vec![];
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if std::fs::symlink_metadata(top.join(CONFIG)).is_ok_and(|m| m.nlink() != 1) {
            return vec![];
        }
    }
    vec![CONFIG.into()]
}

pub(crate) fn verify_repair(repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    let head = clean_head(repo, "test-first")?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let base = adlc_packs::changes::base(&dir)
        .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
    let empty = adlc_packs::changes::empty_tree(&repo.top)
        .map_err(|e| Refusal::new("not-ready", e.message, e.next))?;
    let old = crate::signals::base_config(&repo.top, (base != empty).then_some(&base))?;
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
        "The test-first recovery changed more than test.command since the freeze base.",
        "Restore the other .adlc/config.json settings from the run's base, commit only the test command fix, then call done test-first.",
    ))
}
