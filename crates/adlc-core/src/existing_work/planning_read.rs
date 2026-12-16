use super::{intent, local, owner};
use crate::{
    git::Repo,
    pull_request_step::{GitHubPullRequests, PullRequests},
    refusal::Refusal,
    state::{self, Question, RunState, WaitingFor},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub fn question(count: &Value) -> String {
    format!(
        "This branch already has {count} commits that no run has checked.\nTheir messages and the pull request do not say what the work was for.\nWhat was it for? Reply `stop` to leave these commits alone."
    )
}
fn io_error(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "state-io",
        format!("Cannot write the intent read: {error}."),
        "Make the run folder writable, then call done again.",
    )
}
fn read_host(repo: &Repo, head: &str, branch: &str) -> (Value, String, String) {
    let host = match GitHubPullRequests::for_existing_work(&repo.top) {
        Ok(host) => host,
        Err(reason) => {
            return (
                json!({"status":reason, "token":reason != "no-token", "githubOrigin":reason != "no-github-origin"}),
                String::new(),
                String::new(),
            );
        }
    };
    read_host_with(&host, host.repository(), head, branch)
}
pub fn read_host_with(
    host: &dyn PullRequests,
    repository: &str,
    head: &str,
    branch: &str,
) -> (Value, String, String) {
    let mut facts = json!({"status":"ok","token":true,"githubOrigin":true,"repository":repository,"pullRequests":[],"reviews":[],"reviewPages":[]});
    let pulls = match host.planning_for_commit(head) {
        Ok(pulls) => pulls,
        Err(error) => {
            facts["status"] = json!(if error.code == "head-not-pushed" {
                "not-found"
            } else {
                "error"
            });
            return (facts, String::new(), String::new());
        }
    };
    let matching: Vec<_> = pulls
        .iter()
        .filter(|pr| {
            pr["state"] == "open"
                && pr["headBranch"] == branch
                && pr["headRepo"]
                    .as_str()
                    .is_some_and(|r| r.eq_ignore_ascii_case(repository))
        })
        .collect();
    let mut title = String::new();
    let mut body = String::new();
    if let [pr] = matching.as_slice() {
        title = pr["title"].as_str().unwrap_or_default().into();
        body = pr["body"].as_str().unwrap_or_default().into();
        for page in 1..=3 {
            match host.review_page(pr["number"].as_u64().unwrap(), page) {
                Ok(reviews) => {
                    let count = reviews.len();
                    facts["reviewPages"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!(count));
                    facts["reviews"].as_array_mut().unwrap().extend(reviews);
                    if count < 100 {
                        break;
                    }
                }
                Err(_) => {
                    facts["status"] = json!("error");
                    break;
                }
            }
        }
    }
    facts["pullRequests"] = json!(pulls);
    (facts, title, body)
}

/// Reads the owner of `head` from the host: the record, the pull request title and its body.
fn read_owner(repo: &Repo, head: &str, branch: &str, patch_id: &Value) -> (Value, String, String) {
    let (mut facts, title, body) = read_host(repo, head, branch);
    facts["samePatch"] = json!(same_patch(&repo.top, &facts, head, patch_id));
    let owner = owner::decide(&facts, head, branch, &adlc_evidence::timestamp());
    (owner, title, body)
}

/// Reads the owner again after the core moved the run's commits, when it read the owner before.
/// Intent stays as it was read.
pub(crate) fn reread_owner(repo: &Repo, st: &mut RunState) {
    let branch = st.branch.clone().unwrap_or_default();
    let Some(work) = st.existing_work.as_mut() else {
        return;
    };
    if work.get("owner").is_none() {
        return;
    }
    let head = work["head"].as_str().unwrap_or_default().to_owned();
    work["owner"] = read_owner(repo, &head, &branch, &work["patchId"]).0;
}

/// The approved commits other than `head` whose own work has the run's patch id. A commit
/// that is not in the local object store, or that has no single merge-base, never counts.
fn same_patch(top: &std::path::Path, facts: &Value, head: &str, patch_id: &Value) -> Vec<String> {
    let Some(patch_id) = patch_id.as_str() else {
        return Vec::new();
    };
    let mut commits: Vec<&str> = facts["reviews"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|review| review["state"] == "APPROVED")
        .filter_map(|review| review["commit"].as_str())
        .filter(|commit| *commit != head && is_object_id(commit))
        .collect();
    commits.sort_unstable();
    commits.dedup();
    commits
        .into_iter()
        .filter(|commit| {
            let bases = local::merge_bases(top, commit).unwrap_or_default();
            let [base] = bases.as_slice() else {
                return false;
            };
            adlc_evidence::subject(
                top,
                commit,
                Some(adlc_evidence::Change {
                    base,
                    run: "existing-work",
                }),
            )
            .is_ok_and(|digest| digest.patch_id.as_deref() == Some(patch_id))
        })
        .map(str::to_owned)
        .collect()
}

fn is_object_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn first_done(
    repo: &Repo,
    st: &mut RunState,
    before_read: impl FnOnce(),
) -> Result<bool, Refusal> {
    let Some(work) = st.existing_work.as_ref() else {
        return Ok(false);
    };
    if work.get("owner").is_some() {
        return Ok(false);
    }
    let head = work["head"].as_str().unwrap();
    let base = work["base"].as_str().unwrap();
    before_read();
    let branch = st.branch.as_deref().unwrap_or_default();
    let (owner, title, body) = read_owner(repo, head, branch, &work["patchId"]);
    let hashes = local::read(
        &repo.top,
        &[
            "rev-list",
            "--reverse",
            "--no-merges",
            &format!("{base}..{head}"),
        ],
    )?;
    let mut commits = Vec::new();
    for hash in hashes.lines().take(50) {
        let text = local::read(
            &repo.top,
            &["show", "-s", "--format=%an%x00%ae%x00%B", hash],
        )?;
        let mut fields = text.splitn(3, '\0');
        let author = format!(
            "{} {}",
            fields.next().unwrap_or_default(),
            fields.next().unwrap_or_default()
        );
        commits.push(intent::Commit {
            author,
            author_type: "User".into(),
            merge: false,
            message: fields.next().unwrap_or_default().into(),
        });
    }
    let source = if work["intent"]["source"] == "request" {
        "request"
    } else {
        intent::decide(&title, &body, &commits).source
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    std::fs::write(
        dir.join("intent.txt"),
        intent::file(&title, &body, &commits),
    )
    .map_err(io_error)?;
    let work = st.existing_work.as_mut().unwrap();
    work["owner"] = owner;
    work["intent"] = json!({"source":source});
    if source == "none" {
        st.questions.push(Question {
            id: "D1".into(),
            text: question(&work["commitCount"]),
            options: vec![],
            recommended: None,
            reason: None,
            ..Default::default()
        });
        st.waiting_for = WaitingFor::Owner;
    }
    // Make the host read idempotent even if dispatch configuration subsequently refuses.
    state::save_atomic(&dir, st).map_err(io_error)?;
    Ok(true)
}

pub fn answer(repo: &Repo, st: &mut RunState, id: &str, text: &str) -> Result<(), Refusal> {
    if id != "D1"
        || !st
            .existing_work
            .as_ref()
            .is_some_and(|w| w["intent"]["source"] == "none")
    {
        return Ok(());
    }
    if text.trim().eq_ignore_ascii_case("stop") {
        st.status = state::RunStatus::Stopped;
        return Ok(());
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let empty = format!("sha256:{}", adlc_evidence::lower_hex(&Sha256::digest(b"")));
    let sections: serde_json::Map<_, _> = adlc_ticket::spec::Section::ALL
        .into_iter()
        .map(|section| (section.name().to_string(), json!(empty)))
        .collect();
    std::fs::write(
        dir.join("decisions.json"),
        json!({"D1":sections}).to_string(),
    )
    .map_err(io_error)?;
    st.existing_work.as_mut().unwrap()["intent"] = json!({"source":"answer","decision":"D1"});
    Ok(())
}
