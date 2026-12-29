use super::{intent, local, owner};
use crate::{
    git::Repo,
    pull_request_step::{GitHubPullRequests, PullRequests},
    refusal::Refusal,
    state::{self, Question, RunState, WaitingFor},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The most commit subjects that `D1` shows, and the longest subject in characters.
const SHOWN_SUBJECTS: usize = 10;
const SUBJECT_CHARS: usize = 120;
/// The longest first paragraph of the start context that `D1` shows, in characters.
const PARAGRAPH_CHARS: usize = 600;

/// The run field that holds the asked `D1` text. It stays out of the ticket and the evidence.
pub(crate) const QUESTION_FIELD: &str = "intentQuestion";
/// The run field that holds the login of the user of ADLC's GitHub token. It stays out
/// of the ticket and the evidence.
pub(crate) const RUNNER_FIELD: &str = "runner";

/// A stopped run that made some of the commits that `D1` asks about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedRun {
    pub run: String,
    pub request: String,
    /// How many of the asked commits the stopped run made.
    pub commits: usize,
}

/// The intent question `D1`. `subjects` are the first lines of the commits that ADLC read,
/// oldest first. `context` is the start context, when the run has one. `stopped` names a
/// stopped run that made some of the commits.
pub fn question(
    count: &Value,
    subjects: &[String],
    context: Option<&str>,
    stopped: Option<&StoppedRun>,
) -> String {
    let list = subject_list(subjects);
    let made = stopped.map_or_else(String::new, |stopped| {
        format!(
            "\n\nStopped run {} made {} of these commits. Its request was:\n> {}",
            stopped.run,
            stopped.commits,
            code(&shown(&stopped.request, PARAGRAPH_CHARS))
        )
    });
    match (context, stopped) {
        (Some(context), _) => format!(
            "This branch has {count} commits that no run has checked:{list}{made}\n\nThe agent reports that the chat agreed this:\n> {}\n\nReply `yes` to check the commits against this, write what to add or change, or `stop` to leave these commits alone.",
            code(&first_paragraph(context))
        ),
        (None, Some(_)) => format!(
            "This branch already has {count} commits that no run has checked.{list}{made}\n\nReply `yes` to check the commits against that request, write what the work was for, or `stop` to leave these commits alone."
        ),
        (None, None) => format!(
            "This branch already has {count} commits that no run has checked.{list}\nTheir messages and the pull request do not say what the work was for.\nWhat was it for? Reply `stop` to leave these commits alone."
        ),
    }
}

/// The latest stopped run of `branch` whose recorded commits, from its base to the commit of
/// its run record, are all among the commits from `base` to `head`. A retroactive run made no
/// commits of its own, so it never counts.
fn stopped_run(repo: &Repo, branch: &str, base: &str, head: &str, own: &str) -> Option<StoppedRun> {
    let runs = std::fs::read_dir(state::runs_dir(&repo.common_dir)).ok()?;
    let mut found: Option<(u64, StoppedRun)> = None;
    for name in runs.flatten() {
        let name = name.file_name().to_string_lossy().into_owned();
        if name == own || !crate::ids::is_ticket_id(&name) {
            continue;
        }
        let Ok(st) = state::load(&repo.common_dir, &name) else {
            continue;
        };
        if st.status != state::RunStatus::Stopped
            || st.retroactive.is_some()
            || st.eval
            || st.branch.as_deref() != Some(branch)
        {
            continue;
        }
        let Some(last) = st
            .stopped_head
            .clone()
            .or_else(|| st.run_record.as_ref().map(|written| written.commit.clone()))
        else {
            continue;
        };
        let dir = state::run_dir(&repo.common_dir, &st.run);
        let Ok(Some(from)) =
            crate::signals::recorded_run_base(&repo.top, &dir, st.signal_base.as_ref())
        else {
            continue;
        };
        let count = |args: &[&str]| -> Option<usize> {
            local::read(&repo.top, args).ok()?.trim().parse().ok()
        };
        let made = count(&["rev-list", "--count", &last, &format!("^{from}"), "--"])?;
        let asked = count(&[
            "rev-list",
            "--count",
            &last,
            &format!("^{from}"),
            &format!("^{base}"),
            "--",
        ])?;
        let reached = local::output(&repo.top, &["merge-base", "--is-ancestor", &last, head])
            .is_ok_and(|out| out.status.success());
        if made == 0 || made != asked || !reached {
            continue;
        }
        let at = st.stopped_at.unwrap_or_default();
        if found.as_ref().is_none_or(|(latest, _)| at >= *latest) {
            found = Some((
                at,
                StoppedRun {
                    run: st.run.clone(),
                    request: st.request.clone(),
                    commits: made,
                },
            ));
        }
    }
    found.map(|(_, stopped)| stopped)
}

/// Author text made safe to show: secrets scrubbed, control and hidden characters removed,
/// spaces collapsed, and cut at `limit` characters with the cut marker.
fn shown(text: &str, limit: usize) -> String {
    let known = adlc_evidence::known_from_env();
    let known: Vec<&str> = known.iter().map(String::as_str).collect();
    let text = super::relation::clean(&text.replace(['\n', '\r', '\t'], " "), &known);
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > limit {
        format!(
            "{}{}",
            text.chars().take(limit).collect::<String>(),
            intent::CUT
        )
    } else {
        text
    }
}

/// A code span that holds `text` as it is, so that Markdown in it does not render.
fn code(text: &str) -> String {
    if text.is_empty() {
        return "(empty)".into();
    }
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

fn subject_list(subjects: &[String]) -> String {
    let mut list: String = subjects
        .iter()
        .take(SHOWN_SUBJECTS)
        .map(|subject| {
            format!(
                "\n- {}",
                code(&shown(intent::strip_prefix(subject), SUBJECT_CHARS))
            )
        })
        .collect();
    if subjects.len() > SHOWN_SUBJECTS {
        list.push_str(&format!("\n- and {} more", subjects.len() - SHOWN_SUBJECTS));
    }
    list
}

/// The start context up to its first blank line, on one line.
fn first_paragraph(context: &str) -> String {
    let paragraph: Vec<&str> = context
        .trim()
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .collect();
    shown(&paragraph.join(" "), PARAGRAPH_CHARS)
}

fn io_error(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "state-io",
        format!("Cannot write the intent read: {error}."),
        "Make the run folder writable, then call done again.",
    )
}
fn read_host(repo: &Repo, head: &str, branch: &str) -> (Value, String, String, Option<String>) {
    let host = match GitHubPullRequests::for_retroactive(&repo.top) {
        Ok(host) => host,
        Err(reason) => {
            return (
                json!({"status":reason, "token":reason != "no-token", "githubOrigin":reason != "no-github-origin"}),
                String::new(),
                String::new(),
                None,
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
) -> (Value, String, String, Option<String>) {
    let mut facts = json!({"status":"ok","token":true,"githubOrigin":true,"repository":repository,"pullRequests":[],"reviews":[],"reviewPages":[]});
    let pulls = match host.planning_for_commit(head) {
        Ok(pulls) => pulls,
        Err(error) => {
            facts["status"] = json!(if error.code == "head-not-pushed" {
                "not-found"
            } else {
                "error"
            });
            return (facts, String::new(), String::new(), None);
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
    let mut runner = None;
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
        runner = host
            .viewer_login()
            .ok()
            .filter(|login| owner::login_valid(login));
    }
    facts["pullRequests"] = json!(pulls);
    (facts, title, body, runner)
}

/// Read the first 50 messages from the pinned range, oldest first.
fn read_commits(
    repo: &Repo,
    base: &str,
    head: &str,
    include_merges: bool,
) -> Result<Vec<intent::Commit>, Refusal> {
    let range = format!("{base}..{head}");
    let mut args = vec!["rev-list", "--reverse"];
    if !include_merges {
        args.push("--no-merges");
    }
    args.push(&range);
    let hashes = local::read(&repo.top, &args)?;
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
    Ok(commits)
}

/// Start context is best effort for the host. The owner and intent read still happens at done.
pub(crate) fn start_context(
    repo: &Repo,
    work: &Value,
    branch: &str,
    eval: bool,
) -> Result<String, Refusal> {
    let base = work["base"].as_str().unwrap_or_default();
    let head = work["head"].as_str().unwrap_or_default();
    let commits = read_commits(repo, base, head, true)?;
    let pull = (!eval)
        .then(|| {
            let origin = crate::named_issue::origin(&repo.top)?;
            let host = GitHubPullRequests::for_retroactive(&repo.top).ok()?;
            if !origin.eq_ignore_ascii_case(host.repository()) {
                return None;
            }
            let pulls = host.planning_branch(branch).ok()?;
            let matching: Vec<_> = pulls
                .iter()
                .filter(|pr| {
                    pr["state"] == "open"
                        && pr["head"]["ref"] == branch
                        && pr["head"]["repo"]["full_name"]
                            .as_str()
                            .is_some_and(|name| name.eq_ignore_ascii_case(&origin))
                })
                .collect();
            let [pr] = matching.as_slice() else {
                return None;
            };
            Some((
                pr["title"].as_str().unwrap_or_default().to_owned(),
                pr["body"].as_str().unwrap_or_default().to_owned(),
            ))
        })
        .flatten();
    let (title, body) = pull.unwrap_or_default();
    Ok(intent::start_file(&title, &body, &commits))
}

/// Reads the owner of `head` from the host: the record, the pull request title and its body,
/// and the login of the user of ADLC's GitHub token when the host names one.
fn read_owner(
    repo: &Repo,
    head: &str,
    branch: &str,
    patch_id: &Value,
) -> (Value, String, String, Option<String>) {
    let (mut facts, title, body, runner) = read_host(repo, head, branch);
    facts["samePatch"] = json!(same_patch(&repo.top, &facts, head, patch_id));
    let owner = owner::decide(&facts, head, branch, &adlc_evidence::timestamp());
    (owner, title, body, runner)
}

/// Sets or clears the saved login of the user of ADLC's GitHub token.
fn set_runner(work: &mut Value, runner: Option<String>) {
    match runner {
        Some(login) => work[RUNNER_FIELD] = json!(login),
        None => {
            if let Some(fields) = work.as_object_mut() {
                fields.remove(RUNNER_FIELD);
            }
        }
    }
}

/// Reads the owner again after ADLC moved the run's commits, when it read the owner before.
/// Intent stays as it was read.
pub(crate) fn reread_owner(repo: &Repo, st: &mut RunState) {
    let branch = st.branch.clone().unwrap_or_default();
    let Some(work) = st.retroactive.as_ref() else {
        return;
    };
    if work.get("owner").is_none() {
        return;
    }
    let head = work["head"].as_str().unwrap_or_default().to_owned();
    let patch_id = work["patchId"].clone();
    let (owner, _, _, runner) = read_owner(repo, &head, &branch, &patch_id);
    let Some(work) = st.retroactive.as_mut() else {
        return;
    };
    work["owner"] = owner;
    set_runner(work, runner);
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
                    run: "retroactive",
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
    let Some(work) = st.retroactive.as_ref() else {
        return Ok(false);
    };
    if work.get("owner").is_some() {
        return Ok(false);
    }
    let head = work["head"].as_str().unwrap();
    let base = work["base"].as_str().unwrap();
    before_read();
    let branch = st.branch.as_deref().unwrap_or_default();
    let (owner, title, body, runner) = read_owner(repo, head, branch, &work["patchId"]);
    let commits = read_commits(repo, base, head, false)?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let has_request = work["intent"]["source"] == "request";
    // On a start with no request, a start context always asks the owner to confirm it.
    let context = (!has_request)
        .then(|| crate::start_context::read(&dir))
        .flatten();
    let source = if has_request {
        "request"
    } else if context.is_some() {
        "none"
    } else {
        intent::decide(&title, &body, &commits).source
    };
    let path = dir.join("intent.txt");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    let latest = intent::file(&title, &body, &commits);
    if text != latest {
        for line in latest.split_inclusive('\n') {
            if text.len() + line.len() > 16 * 1024 {
                break;
            }
            text.push_str(line);
        }
    }
    std::fs::write(path, text).map_err(io_error)?;
    let text = if source == "none" {
        let subjects = local::read(
            &repo.top,
            &[
                "log",
                "--reverse",
                "--no-merges",
                "--format=%s",
                &format!("{base}..{head}"),
            ],
        )?;
        let subjects: Vec<String> = subjects.lines().map(str::to_owned).collect();
        let stopped = stopped_run(repo, branch, base, head, &st.run);
        Some(question(
            &work["commitCount"],
            &subjects,
            context.as_deref(),
            stopped.as_ref(),
        ))
    } else {
        None
    };
    let work = st.retroactive.as_mut().unwrap();
    work["owner"] = owner;
    work["intent"] = json!({"source":source});
    set_runner(work, runner);
    if let Some(text) = text {
        // The ticket's `Intent` decision holds the text that the owner saw.
        work[QUESTION_FIELD] = json!(text);
        st.questions.push(Question {
            id: "D1".into(),
            text,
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
            .retroactive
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
    st.retroactive.as_mut().unwrap()["intent"] = json!({"source":"answer","decision":"D1"});
    Ok(())
}
