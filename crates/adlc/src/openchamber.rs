//! What ADLC tells an agent whose chat runs inside OpenChamber (contract §7.2, "OpenChamber
//! links and waits").
//!
//! The chat links the plan's spec and the run's pull request to itself, so the Work Status
//! panel shows them, and starts the extension's waits so a new check, conflict or review, or a
//! child run's finish, wakes it without a poll. The text names ADLC's own extension waits
//! (`adlc/pr-feedback` and `adlc/child-run`).

use crate::git::Repo;
use crate::state::RunState;
use serde_json::json;

/// The most bytes a branch or folder piece keeps in the spec link; the rest is percent-encoded.
fn url_piece(text: &str, allow_slash: bool) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) || (allow_slash && byte == b'/')
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The https link of the spec file in run folder `folder` on `branch` of `slug`.
pub(crate) fn spec_link(slug: &str, branch: &str, folder: &str) -> String {
    format!(
        "https://github.com/{slug}/blob/{}/.adlc/changes/{}/spec.md",
        url_piece(branch, true),
        url_piece(folder, false),
    )
}

/// The https link of the run's spec on its branch. Stable while the branch is pushed: the link
/// names the branch, so a later edit of the spec shows under the same address.
pub(crate) fn spec_url(repo: &Repo, st: &RunState) -> Option<String> {
    if st.eval {
        return None;
    }
    let slug = crate::named_issue::origin(&repo.top)?;
    let branch = st.branch.as_deref().filter(|branch| !branch.is_empty())?;
    Some(spec_link(&slug, branch, st.folder()))
}

/// The OpenChamber tool call that links `url` to the chat.
fn link_call(url: &str, title: &str) -> String {
    let link = json!({"url": url, "title": title, "kind": "change"});
    format!(
        "call the openchamber tool with action \"session.link\" and parameters {}",
        json!({"link": link})
    )
}

/// The OpenChamber tool call that starts wait `source` with `args`.
fn wait_call(source: &str, args: serde_json::Value) -> String {
    format!(
        "call the openchamber tool with action \"wait.start\" and parameters {}",
        json!({"source": source, "args": args})
    )
}

/// The extra packet instruction for OpenChamber chats: link the spec while the plan is open and
/// the pull request when the run finishes, and start the feedback wait after the pull request
/// opens. `None` outside OpenChamber, in eval runs, or when there is nothing to say.
pub(crate) fn packet_instruction(
    repo: &Repo,
    st: &RunState,
    step: Option<&str>,
    finished: bool,
) -> Option<String> {
    if st.eval || crate::worktree::Host::detect() != crate::worktree::Host::OpenChamber {
        return None;
    }
    let spec = (!finished
        && matches!(step, Some("plan" | "plan-approval" | "questions"))
        && crate::approve::spec_path(repo, st.folder()).is_file())
    .then(|| spec_url(repo, st))
    .flatten();
    let closed = finished
        .then_some(st.pull_request.as_ref())
        .flatten()
        .map(|pull| closed_instruction(&pull.url, pull.number, &st.run));
    let text = [spec.as_deref().map(spec_instruction), closed]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    (!text.is_empty()).then_some(text)
}

/// The instruction that links the spec to the chat.
pub(crate) fn spec_instruction(url: &str) -> String {
    format!(
        "In OpenChamber, link the spec to this chat: {}.",
        link_call(url, "ADLC plan spec")
    )
}

/// The instruction that links the pull request to the chat and starts the feedback wait.
pub(crate) fn closed_instruction(url: &str, number: u64, run: &str) -> String {
    let title = format!("Pull request #{number}");
    format!(
        "In OpenChamber, link the pull request to this chat: {}. Then start the wait so a new check, conflict, review or comment wakes this chat: {}, and end your turn.",
        link_call(url, &title),
        wait_call("adlc/pr-feedback", json!({"run": run}))
    )
}

/// The extra line for a leader chat's `status` reply: start the child-run wait so the leader
/// wakes when the child needs the owner, finishes or fails.
pub(crate) fn leader_instruction(run: &str) -> Option<String> {
    if crate::worktree::Host::detect() != crate::worktree::Host::OpenChamber {
        return None;
    }
    Some(format!(
        "In OpenChamber, start the wait so this child run wakes you when it needs the owner, finishes or fails: {}, then end your turn.",
        wait_call("adlc/child-run", json!({"run": run}))
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spec_link_encodes_the_branch_and_keeps_its_slashes() {
        assert_eq!(url_piece("feat/hello world", true), "feat/hello%20world");
        assert_eq!(url_piece("t-abc123", false), "t-abc123");
        assert_eq!(url_piece("a/b", false), "a%2Fb");
    }

    #[test]
    fn the_spec_and_closed_lines_name_the_spec_and_pull_request() {
        let spec = spec_instruction(
            "https://github.com/example/project/blob/feat/x/.adlc/changes/t-1/spec.md",
        );
        assert!(spec.contains("session.link"));
        assert!(spec.contains("ADLC plan spec"));
        let closed = closed_instruction("https://github.com/example/project/pull/7", 7, "T-1");
        assert!(closed.contains("Pull request #7"));
        assert!(closed.contains("adlc/pr-feedback"));
        assert!(closed.contains("\"run\":\"T-1\""));
        assert!(closed.contains("end your turn"));
    }

    #[test]
    fn link_and_wait_calls_name_the_tool_and_the_extension_wait() {
        let link = link_call(
            "https://github.com/example/project/pull/7",
            "Pull request #7",
        );
        assert!(link.contains("session.link"));
        assert!(link.contains("\"kind\":\"change\""));
        let wait = wait_call("adlc/pr-feedback", json!({"run": "T-1"}));
        assert!(wait.contains("wait.start"));
        assert!(wait.contains("\"source\":\"adlc/pr-feedback\""));
        assert!(wait.contains("\"run\":\"T-1\""));
        let child = wait_call("adlc/child-run", json!({"run": "T-2"}));
        assert!(child.contains("\"source\":\"adlc/child-run\""));
    }
}
