//! Owner-confirmed commits with git hooks in `minimal` (contract §7.2, kind
//! `commit-with-hooks`).
//!
//! 1. The request names the exact commit command. The page lists each hook that git
//!    would run and the reason.
//! 2. A confirmed page saves a single-use grant in the run folder. It binds the
//!    requesting session, the command and a digest of the hooks.
//! 3. `tool-before` lets that exact command run its hooks once, while the hooks still
//!    match the digest. The allow removes the grant.
use crate::remote_run::one_line;
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// The `confirm` kind.
pub(crate) const KIND: &str = "commit-with-hooks";
/// The grant file in the run folder.
const GRANT_FILE: &str = "commit-with-hooks.json";
/// A grant that is not used within this time expires, like a confirmation record.
const GRANT_TTL_MS: u64 = 24 * 60 * 60 * 1000;
const MAX_COMMAND: usize = 2000;

/// The owner's permission to run one commit command with its hooks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Grant {
    session: String,
    command: String,
    hooks: String,
    time: u64,
}

fn refused(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next)
}

/// The branch and commit that HEAD names, as the page shows them.
fn head(top: &Path) -> Result<String, Refusal> {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(top)
            .args(args)
            .env("LC_ALL", "C")
            .output()
            .ok()
    };
    let commit = git(&["rev-parse", "--verify", "-q", "HEAD"])
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|commit| !commit.is_empty())
        .ok_or_else(|| {
            refused(
                "confirmation-io",
                "Cannot read the commit that HEAD names.",
                "Check the repository, then call confirm again.",
            )
        })?;
    let branch = git(&["symbolic-ref", "-q", "HEAD"])
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_else(|| "detached".into());
    Ok(format!("{branch} at {commit}"))
}

/// The digest of every hook that git would run in `top` and of HEAD, with the
/// page lines for the hooks and HEAD. A changed hook file, config value, branch or
/// commit changes the digest.
fn hooks(top: &Path) -> Result<(String, Vec<String>, String), Refusal> {
    let list = adlc_paths::hooks::list(&top.to_string_lossy()).map_err(|reason| {
        refused(
            "confirmation-io",
            reason,
            "Check the git hooks folder and git config, then call confirm again.",
        )
    })?;
    let mut bytes = Vec::new();
    for hook in &list {
        for part in [hook.label.as_bytes(), &hook.content] {
            bytes.extend_from_slice(&(part.len() as u64).to_le_bytes());
            bytes.extend_from_slice(part);
        }
    }
    let head = head(top)?;
    bytes.extend_from_slice(&(head.len() as u64).to_le_bytes());
    bytes.extend_from_slice(head.as_bytes());
    let labels = list.into_iter().map(|hook| hook.label).collect();
    Ok((adlc_evidence::sha256(&bytes), labels, head))
}

/// Check a request and build its page text. Returns the detail and the hooks digest.
pub(crate) fn request(
    repo: &Repo,
    st: &RunState,
    params: &Value,
    reason: &str,
) -> Result<(String, String), Refusal> {
    let command = params["command"]
        .as_str()
        .filter(|command| !command.trim().is_empty() && command.len() <= MAX_COMMAND)
        .ok_or_else(|| {
            refused(
                "bad-request",
                "A commit confirmation needs the exact commit command in params.command.",
                "Pass the git add and git commit command that the guard refused, unchanged.",
            )
        })?;
    if !adlc_paths::shell::is_commit_form(command) {
        return Err(refused(
            "bad-request",
            "params.command is not a commit form that `minimal` accepts.",
            "Pass `git add <paths>` and `git commit -m \"<message>\"`, joined with `&&`, as the guard reads them.",
        ));
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let step = state::step_id(&dir, st.open);
    if step.as_deref() != Some("minimal") {
        return Err(refused(
            "confirmation-step",
            "Only the `minimal` step asks before a commit runs git hooks.",
            "Commit normally, or call next to see the current step.",
        ));
    }
    let (digest, labels, head) = hooks(&repo.top)?;
    if labels.is_empty() {
        return Err(refused(
            "confirmation-step",
            "No git hooks would run for this commit.",
            "Run the commit without a confirmation.",
        ));
    }
    let list: String = labels.iter().map(|label| format!("\n- {label}")).collect();
    let detail = format!(
        "Run: {}\nStep: minimal\nHEAD: {head}\nHooks that will run:{list}\nGit runs these hooks as project code during this commit. `minimal` runs no project code otherwise. This allows the exact command once, while the hooks, the branch and HEAD stay unchanged.\nBranch: {}\nCommand: {}\nReason: {}",
        st.run,
        one_line(st.branch.as_deref().unwrap_or("detached")),
        one_line(command),
        one_line(reason),
    );
    Ok((detail, digest))
}

/// Save the grant for a confirmed page. The caller holds the run lock and has
/// checked the run state.
pub(crate) fn confirmed(repo: &Repo, st: &RunState, pending: &Value) -> Result<Value, Refusal> {
    let stale = || {
        refused(
            "confirmation-stale",
            "The run, its git hooks or HEAD changed after the confirmation was shown.",
            "Call confirm with kind commit-with-hooks again.",
        )
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if state::step_id(&dir, st.open).as_deref() != Some("minimal") {
        return Err(stale());
    }
    let (digest, _, _) = hooks(&repo.top)?;
    if pending["planDigest"].as_str() != Some(digest.as_str()) {
        return Err(stale());
    }
    let session = pending["session"].as_str().ok_or_else(stale)?;
    let command = pending["params"]["command"].as_str().ok_or_else(stale)?;
    let grant = Grant {
        session: session.into(),
        command: command.into(),
        hooks: digest.clone(),
        time: crate::engine::now_millis(),
    };
    state::save_json_atomic(&dir, GRANT_FILE, &grant).map_err(|error| {
        refused(
            "confirmation-io",
            format!("Cannot save the commit permission: {error}."),
            "Check the run folder, then call confirm with kind commit-with-hooks again.",
        )
    })?;
    Ok(json!({"ok":true,"run":st.run,"commitWithHooks":{"command":command,"hooks":digest}}))
}

fn load(dir: &Path) -> Option<Grant> {
    let bytes = std::fs::read(dir.join(GRANT_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The confirmed command for `session` in `run`, while the grant is fresh and the
/// hooks still match it.
pub(crate) fn command(repo: &Repo, run: &str, session: &str) -> Option<String> {
    let grant = load(&state::run_dir(&repo.common_dir, run))?;
    let now = crate::engine::now_millis();
    let fresh = grant.time <= now.saturating_add(5 * 60 * 1000)
        && now.saturating_sub(grant.time) < GRANT_TTL_MS;
    (fresh && grant.session == session && hooks(&repo.top).ok()?.0 == grant.hooks)
        .then_some(grant.command)
}

/// Remove the grant after the guard allowed its command. Returns whether it was used.
pub(crate) fn consume(repo: &Repo, run: &str, session: &str, command: &str) -> bool {
    let dir = state::run_dir(&repo.common_dir, run);
    let Ok(_lock) = state::lock(&dir) else {
        return false;
    };
    let Some(grant) = load(&dir) else {
        return false;
    };
    if grant.session != session || grant.command != command {
        return false;
    }
    if std::fs::remove_file(dir.join(GRANT_FILE)).is_err() {
        return false;
    }
    state::sync_dir(&dir);
    let _ = state::append_log(
        &dir,
        &json!({"ts":crate::engine::now_millis(),"event":"commit-with-hooks-used","session":session}),
    );
    true
}

#[cfg(test)]
#[path = "commit_hooks_tests.rs"]
mod tests;
