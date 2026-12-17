//! Core-owned planning question for workspace test scopes.
use crate::{
    git::Repo,
    init,
    refusal::Refusal,
    state::{self, Question, RunState},
};
use adlc_packs::{
    config::{ApprovedScope, ApprovedScopes, write_approved_scopes},
    scope_derive::{ProposedScope, is_affected_command, propose_scopes},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) const QUESTION: &str = "test-scopes";
pub(crate) const CONFIG: &str = adlc_paths::decide::TEST_CONFIG_PATH;
pub(crate) const PROPOSED_SCOPES_FILE: &str = "proposed-scopes.json";

pub(crate) const OPT_ADD_IN_PR: &str = "Add in this PR";
pub(crate) const OPT_THIS_RUN: &str = "Use for this run (separate PR later)";
pub(crate) const OPT_SKIP: &str = "Skip";
const OPTIONS: [&str; 3] = [OPT_ADD_IN_PR, OPT_THIS_RUN, OPT_SKIP];

const CLEAN_NEXT: &str =
    "Review the changes to .adlc/config.json and have the owner commit or remove them, then retry.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    AddInPr,
    UseForRun,
    Skip,
}

impl Choice {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::AddInPr => OPT_ADD_IN_PR,
            Self::UseForRun => OPT_THIS_RUN,
            Self::Skip => OPT_SKIP,
        }
    }
}

pub(crate) fn parse_choice(text: &str) -> Option<Choice> {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case(OPT_ADD_IN_PR) {
        Some(Choice::AddInPr)
    } else if trimmed.eq_ignore_ascii_case(OPT_THIS_RUN) {
        Some(Choice::UseForRun)
    } else if trimmed.eq_ignore_ascii_case(OPT_SKIP) {
        Some(Choice::Skip)
    } else {
        None
    }
}

pub(crate) fn validate_answer(text: &str) -> Result<Choice, Refusal> {
    parse_choice(text).ok_or_else(|| {
        Refusal::new(
            "not-an-answer",
            format!("`{}` is not one of the test-scopes options.", text.trim()),
            format!(
                "Ask the owner to choose one of: {}. Submit their chosen option with answer test-scopes. The question stays open.",
                OPTIONS.join(", ")
            ),
        )
    })
}

pub(crate) fn pending(st: &RunState) -> bool {
    st.questions.iter().any(|q| q.id == QUESTION)
}

pub(crate) fn answered(st: &RunState) -> bool {
    st.answers.iter().any(|a| a.question == QUESTION)
}

pub(crate) fn committed(st: &RunState) -> bool {
    st.answers
        .iter()
        .any(|a| a.question == QUESTION && parse_choice(&a.text) == Some(Choice::AddInPr))
}

fn has_github_workflows(top: &Path) -> bool {
    let dir = top.join(".github").join("workflows");
    let Ok(meta) = std::fs::symlink_metadata(&dir) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        let is_yaml = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext, "yml" | "yaml"));
        is_yaml
            && std::fs::symlink_metadata(&path)
                .is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
    })
}

pub(crate) fn question(
    repo: &Repo,
    st: &RunState,
    steps: &[String],
) -> Result<Option<Question>, Refusal> {
    if !steps
        .iter()
        .any(|s| matches!(s.as_str(), "test-first" | "base-proof" | "build"))
        || answered(st)
    {
        return Ok(None);
    }
    let Ok(text) = adlc_paths::config::read_regular_to_string(&repo.top.join(CONFIG)) else {
        return Ok(None);
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    let Some(test) = value.get("test").and_then(Value::as_object) else {
        return Ok(None);
    };
    let Some(test_command) = test
        .get("command")
        .and_then(Value::as_str)
        .filter(|cmd| !cmd.trim().is_empty())
    else {
        return Ok(None);
    };
    let has_scopes = match test.get("scopes") {
        None | Some(Value::Null) => false,
        Some(Value::Array(list)) => !list.is_empty(),
        Some(_) => return Ok(None),
    };
    if has_scopes || is_affected_command(test_command) {
        return Ok(None);
    }
    let proposal = propose_scopes(&repo.top, None);
    let non_root = proposal.scopes.iter().filter(|s| !s.dir.is_empty()).count();
    if proposal.scopes.len() < 2 && non_root == 0 {
        return Ok(None);
    }
    let count = proposal.scopes.len();
    let preview_limit = 5;
    let mut lines = Vec::new();
    for scope in proposal.scopes.iter().take(preview_limit) {
        lines.push(format!(
            "- `{}` -> `{}`",
            scope.paths.join(", "),
            scope.command
        ));
    }
    if count > preview_limit {
        lines.push(format!("- ... and {} more", count - preview_limit));
    }
    let mut prompt = format!(
        "This repository has `test.command` (`{test_command}`) without `test.scopes`. The core found {count} workspace test scope(s):\n{}\nAdd `test.scopes` to `.adlc/config.json` in this PR, use these scopes for this run only (and open a separate config PR later), or skip?",
        lines.join("\n")
    );
    if test.get("broadTests").is_none() && has_github_workflows(&repo.top) {
        prompt.push_str(
            "\nNote: `.github/workflows` has workflow files and `test.broadTests` is unset. You can also set `test.broadTests: \"ci\"` with `test.ciChecks` to send broad tests to CI.",
        );
    }
    Ok(Some(Question {
        id: QUESTION.into(),
        text: prompt,
        options: OPTIONS.into_iter().map(String::from).collect(),
        recommended: Some(OPT_ADD_IN_PR.into()),
        reason: Some("Scoped test commands run only the changed packages' tests.".into()),
        ..Default::default()
    }))
}

fn clean_head(repo: &Repo, step: &str) -> Result<String, Refusal> {
    crate::statements::require_clean_under(repo, step, CONFIG, CLEAN_NEXT)?;
    let head = crate::statements::head(repo)?;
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

fn to_approved(scopes: &[ProposedScope]) -> Vec<ApprovedScope> {
    scopes
        .iter()
        .map(|scope| ApprovedScope {
            paths: scope.paths.clone(),
            command: scope.command.clone(),
            name: None,
            dependents: Vec::new(),
        })
        .collect()
}

pub(crate) fn answer(
    repo: &Repo,
    st: &mut RunState,
    text: &str,
) -> Result<Option<String>, Refusal> {
    let choice = validate_answer(text)?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    match choice {
        Choice::Skip => Ok(None),
        Choice::UseForRun => {
            let proposal = propose_scopes(&repo.top, None);
            if proposal.scopes.is_empty() {
                return Err(Refusal::new(
                    "test-scopes-write",
                    "No workspace test scopes were found to approve for this run.",
                    "Answer Skip or restore the workspace manifests, then answer test-scopes again.",
                ));
            }
            let approved = ApprovedScopes {
                scopes: to_approved(&proposal.scopes),
                config_sha256: None,
            };
            write_approved_scopes(&dir, &approved)
                .map_err(|e| Refusal::new("test-scopes-write", e.message, e.next))?;
            let proposed = json!({
                "schema": "adlc.proposed-scopes/1",
                "scopes": proposal
                    .scopes
                    .iter()
                    .map(ProposedScope::to_config_value)
                    .collect::<Vec<_>>(),
            });
            state::save_json_atomic(&dir, PROPOSED_SCOPES_FILE, &proposed).map_err(|e| {
                Refusal::new(
                    "state-io",
                    format!("Cannot save {PROPOSED_SCOPES_FILE}: {e}."),
                    "Make the run folder writable, then answer test-scopes again.",
                )
            })?;
            let _ = state::append_log(
                &dir,
                &json!({
                    "ts": crate::engine::now_millis(),
                    "event": "test-scopes-approved",
                    "mode": "run-only",
                    "count": proposal.scopes.len(),
                }),
            );
            Ok(Some(format!(
                "Approved {} workspace test scope(s) for this run only; .adlc/config.json is unchanged. You can open a separate PR to add test.scopes to .adlc/config.json for future runs.",
                proposal.scopes.len()
            )))
        }
        Choice::AddInPr => {
            if repo.branch.is_none() || repo.branch != st.branch {
                return Err(Refusal::new(
                    "wrong-branch",
                    "Test scopes must be committed on the run branch.",
                    "Return to the run's checkout and answer the question again.",
                ));
            }
            clean_head(repo, "plan")?;
            let proposal = propose_scopes(&repo.top, None);
            if proposal.scopes.is_empty() {
                return Err(Refusal::new(
                    "test-scopes-write",
                    "No workspace test scopes were found to add to .adlc/config.json.",
                    "Answer Skip or restore the workspace manifests, then answer test-scopes again.",
                ));
            }
            let git = || {
                adlc_evidence::git_publish_command(&repo.top)
                    .map_err(|e| Refusal::new("test-scopes-write", e.message, e.next))
            };
            // Resolve the trusted Git command before changing the checkout.
            let mut add = git()?;
            let mut commit = git()?;
            init::write_test_scopes(&repo.top, &proposal.scopes)?;
            let config_bytes = std::fs::read(repo.top.join(CONFIG)).map_err(|e| {
                Refusal::new(
                    "test-scopes-write",
                    format!("Cannot read {CONFIG} after writing test.scopes: {e}"),
                    "Restore only .adlc/config.json to HEAD (index and working tree), then answer again.",
                )
            })?;
            let config_sha256 = adlc_evidence::lower_hex(&Sha256::digest(&config_bytes));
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
                        "chore(adlc): add test.scopes",
                        "--",
                        CONFIG,
                    ]),
                ),
            ] {
                let failed = |error: &str| {
                    Refusal::new(
                        "test-scopes-write",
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
            let approved = ApprovedScopes {
                scopes: to_approved(&proposal.scopes),
                config_sha256: Some(config_sha256),
            };
            write_approved_scopes(&dir, &approved)
                .map_err(|e| Refusal::new("test-scopes-write", e.message, e.next))?;
            let head = crate::statements::head(repo)?;
            let _ = state::append_log(
                &dir,
                &json!({
                    "ts": crate::engine::now_millis(),
                    "event": "test-scopes-committed",
                    "commit": head,
                    "count": proposal.scopes.len(),
                }),
            );
            Ok(None)
        }
    }
}

pub(crate) fn persist(repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    state::save_atomic(&dir, st).map_err(|e| {
        Refusal::new(
            "state-io",
            format!("Cannot save the test-scopes answer: {e}."),
            "Make the run folder writable, then retry.",
        )
    })
}

pub(crate) fn require_clean_for_approval(repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    if committed(st) {
        crate::existing_work::local::check_moved(repo, st)?;
        clean_head(repo, "plan-approval")?;
    }
    Ok(())
}

/// Permit only valid test-setting changes in an existing-work branch's
/// otherwise plan-only history. Inspect every commit, not just the final diff.
pub(crate) fn planning_config_history(repo: &Repo, st: &RunState, head: &str) -> bool {
    if !pending(st) && !committed(st) {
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
            crate::test_command::committed_command(&repo.top, commit)
                .is_ok_and(|command| command.is_some())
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
