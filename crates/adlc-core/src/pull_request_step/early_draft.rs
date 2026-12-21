//! The draft pull request that the core opens before review (contract §6, "`pull-request`: the
//! early draft"). CI, preview deploys and bot findings then run while review runs, and a run
//! that stops in review still leaves a pull request. Opening it is best effort: a failure never
//! blocks the run, and `pull-request` then opens the pull request as before.
use super::{GitHubPullRequests, PlanPull};
use crate::{git::Repo, refusal::Refusal, state::RunState};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// The record of the early draft, in the run folder.
const FILE: &str = "early-draft.json";
const SCHEMA: &str = "adlc.early-draft/1";

/// The interim description. The `pull-request` step replaces it.
pub(crate) const INTERIM_BODY: &str = "This draft opened before review, so that CI and reviewers can see the change early. Review is still running. The run replaces this description when it ends.";

/// The steps before which the core opens the early draft: the first review step of the run.
const BEFORE: &[&str] = &["review", "second-opinion"];

/// What the core did about the early draft of one run.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub schema: String,
    /// The commit that the core pushed for the draft.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The pull request that the draft is, when the core opened or found one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull: Option<PlanPull>,
    /// Whether the core found an open pull request of the branch instead of opening one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reused: bool,
    /// Why the core opened no draft, when it did not try the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// Why opening the draft failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The early draft record of the run in `dir`.
pub(crate) fn stored(dir: &Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
}

/// The pull request that the core opened, or found, before review.
pub(crate) fn pull(dir: &Path) -> Option<PlanPull> {
    stored(dir).and_then(|record| record.pull)
}

/// The caveat for the description when the core could not open the early draft.
pub(crate) fn caveat(dir: &Path) -> Option<String> {
    let record = stored(dir)?;
    let why = record.error.or(record.skipped)?;
    Some(format!(
        "The core could not open the draft pull request before review, so CI and reviewers saw the change only at the end: {why}"
    ))
}

/// Whether the core wants an early draft at `step`, the step that is open after a `done`.
pub(crate) fn wanted_at(step: &str, eval: bool, hold: bool) -> bool {
    !eval && !hold && BEFORE.contains(&step)
}

/// The interim title: the plan title, when it matches the repository's title pattern and holds
/// no CI-skip marker. `Err` holds why the core cannot use it.
pub(crate) fn interim_title(
    title: Option<&str>,
    pattern: Option<&str>,
    skip_tokens: &[String],
) -> Result<String, String> {
    let title = title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .ok_or("the plan has no title.")?;
    if super::has_skip_marker(title, skip_tokens) {
        return Err("the plan title holds a CI-skip marker.".into());
    }
    if let Some(pattern) = pattern {
        let regex = regex::Regex::new(pattern)
            .map_err(|_| "the repository's pullRequest.titlePattern is not valid.".to_string())?;
        if !regex.is_match(title) {
            return Err(format!(
                "the plan title does not match the repository's pullRequest.titlePattern `{pattern}`."
            ));
        }
    }
    Ok(title.to_owned())
}

/// The interim description, with the spec at `commit` when the host has a URL for it.
fn interim_body(top: &Path, dir: &Path, run: &str, commit: &str) -> String {
    let spec = super::guide::spec_path(&crate::state::folder_in_dir(dir, run));
    match super::commit_has(top, commit, &spec)
        .then(|| super::blob_url(top, commit, &spec))
        .flatten()
    {
        Some(url) => format!("{INTERIM_BODY}\n\nSpec: {url}"),
        None => INTERIM_BODY.to_owned(),
    }
}

/// The title of the early draft, from the plan and the config of the run base.
fn title(top: &Path, dir: &Path, run: &str) -> Result<String, String> {
    let state: Value = std::fs::read(dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let config = super::run_base_config(top, dir, &state).map_err(|refusal| refusal.message)?;
    let pattern = super::guide::title_pattern(config.as_ref()).map_err(|r| r.message)?;
    let tokens = match &config {
        Some(config) => super::repository_skip_tokens(config).map_err(|r| r.message)?,
        None => Vec::new(),
    };
    interim_title(
        crate::planning::plan_title(top, run).as_deref(),
        pattern.as_deref(),
        &tokens,
    )
}

/// Push the run branch at `head` and open the draft on `host`, or find the open pull request of
/// the branch.
fn open_with(
    repo: &Repo,
    st: &RunState,
    dir: &Path,
    head: &str,
    title: Result<String, String>,
    host: &GitHubPullRequests,
) -> Record {
    let mut record = Record {
        schema: SCHEMA.into(),
        ..Record::default()
    };
    let title = match title {
        Ok(title) => title,
        Err(why) => {
            record.skipped = Some(why);
            return record;
        }
    };
    let opened = || -> Result<(PlanPull, bool), Refusal> {
        let base = crate::publication::publish_plan(repo, st, head)?;
        let branch = st
            .branch
            .as_deref()
            .expect("publication verified the branch");
        if let Some(pull) = host.find_plan_pull(branch, None)? {
            return Ok((pull, true));
        }
        // A run on an unmerged parent branch opens its pull request against that branch, so the
        // diff shows the run's own commits only (contract §6, "`pull-request`: the early draft").
        let base =
            crate::signals::active_stack(&repo.top, dir, head).map_or(base, |stack| stack.branch);
        let body = interim_body(&repo.top, dir, &st.run, head);
        Ok((host.create_plan_draft(branch, &base, &title, &body)?, false))
    };
    record.commit = Some(head.to_owned());
    match opened() {
        Ok((pull, reused)) => {
            record.pull = Some(pull);
            record.reused = reused;
        }
        Err(refusal) => record.error = Some(refusal.message),
    }
    record
}

fn save(dir: &Path, record: &Record) {
    let _ = std::fs::write(
        dir.join(FILE),
        serde_json::to_vec(record).expect("serialize record"),
    );
    let mut event = json!({"event": "early-draft"});
    if let Some(pull) = &record.pull {
        event["number"] = json!(pull.number);
        event["reused"] = json!(record.reused);
    }
    if let Some(why) = record.error.as_ref().or(record.skipped.as_ref()) {
        event["result"] = json!("not-opened");
        event["reason"] = json!(why);
    } else {
        event["result"] = json!("opened");
    }
    let _ = crate::state::append_log(dir, &event);
}

/// After a `done` that left `step` open: open the early draft once per run, when the run wants
/// one. The reply's `earlyDraft` says what happened. It never changes the step's result.
pub(crate) fn after_done(repo: &Repo, st: &RunState, step: &str, hold: bool, reply: &mut Value) {
    after_done_with(repo, st, step, hold, reply, |dir| {
        (
            title(&repo.top, dir, &st.run),
            GitHubPullRequests::for_early_draft(&repo.top),
        )
    });
}

type Inputs = (Result<String, String>, Result<GitHubPullRequests, Refusal>);

fn after_done_with(
    repo: &Repo,
    st: &RunState,
    step: &str,
    hold: bool,
    reply: &mut Value,
    inputs: impl FnOnce(&Path) -> Inputs,
) {
    if !wanted_at(step, st.eval, hold) || st.branch.is_none() {
        return;
    }
    let dir = crate::state::run_dir(&repo.common_dir, &st.run);
    // One try per run. A pull request that team review or the owner read found is the draft.
    if stored(&dir).is_some() || super::artifacts::open_pull(&dir).is_some() {
        return;
    }
    if !crate::publication::has_origin(repo).unwrap_or(false) {
        return;
    }
    let Ok(head) = crate::git::git(&repo.top, &["rev-parse", "--verify", "HEAD"]) else {
        return;
    };
    let record = match inputs(&dir) {
        (title, Ok(host)) => open_with(repo, st, &dir, head.trim(), title, &host),
        (_, Err(refusal)) => Record {
            schema: SCHEMA.into(),
            error: Some(refusal.message),
            ..Record::default()
        },
    };
    save(&dir, &record);
    reply["earlyDraft"] = match (
        &record.pull,
        record.error.as_ref().or(record.skipped.as_ref()),
    ) {
        (Some(pull), _) => {
            json!({"ok": true, "number": pull.number, "url": pull.url, "reused": record.reused})
        }
        (None, why) => json!({"ok": false, "message": why}),
    };
    if record.pull.is_some() {
        super::artifacts::publish_visual_early(&repo.top, &dir, &st.run, st.eval);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_wants_an_early_draft_only_before_the_first_review_step() {
        let rows: &[(&str, &str, bool, bool, bool)] = &[
            ("review", "review", false, false, true),
            (
                "second opinion without review",
                "second-opinion",
                false,
                false,
                true,
            ),
            ("mutation", "mutation", false, false, false),
            ("pull-request", "pull-request", false, false, false),
            ("eval run", "review", true, false, false),
            ("held pull request", "review", false, true, false),
        ];
        for (name, step, eval, hold, want) in rows {
            assert_eq!(wanted_at(step, *eval, *hold), *want, "{name}");
        }
    }

    /// A run on branch `change`, with origin holding `main`, and its run folder.
    fn git(dir: &Path, args: &[&str]) -> String {
        crate::testutil::git(dir, args).unwrap().trim().to_owned()
    }

    fn run_repo(label: &str) -> (crate::testutil::Scratch, Repo, RunState) {
        let dir = crate::testutil::temp_repo(label);
        git(&dir, &["commit", "--quiet", "--allow-empty", "-m", "base"]);
        git(&dir, &["branch", "-M", "main"]);
        let origin = dir.join(".git/origin.git");
        git(
            &dir,
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                origin.to_str().unwrap(),
            ],
        );
        git(&dir, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git(&dir, &["push", "--quiet", "origin", "main"]);
        git(&dir, &["remote", "set-head", "origin", "main"]);
        git(&dir, &["switch", "--quiet", "-c", "change"]);
        git(
            &dir,
            &["commit", "--quiet", "--allow-empty", "-m", "feat: work"],
        );
        let repo = crate::git::discover(&dir).unwrap();
        let st: RunState = serde_json::from_value(json!({
            "run": "T-1", "request": "Synthetic request", "session": "s-1", "open": 0,
            "status": "open", "flail": {}, "waiting_for": "agent", "questions": [],
            "answers": [], "branch": "change",
        }))
        .unwrap();
        std::fs::create_dir_all(crate::state::run_dir(&repo.common_dir, &st.run)).unwrap();
        (dir, repo, st)
    }

    fn host(server: &super::super::host_fixture::Server) -> GitHubPullRequests {
        GitHubPullRequests(
            adlc_evidence::GitHub::new(
                server.url.clone(),
                "example/project".into(),
                adlc_evidence::Secret::new(["synthetic", "write"].join("-")),
            )
            .unwrap(),
        )
    }

    fn pull(number: u64) -> Value {
        json!({"number":number,"html_url":format!("https://github.com/example/project/pull/{number}"),
            "user":{"login":"owner"},"state":"open","draft":true,
            "head":{"ref":"change","repo":{"full_name":"example/project"}}})
    }

    #[test]
    fn the_core_opens_one_draft_before_review_and_pull_request_reuses_it() {
        let (_scratch, repo, st) = run_repo("early-draft-open");
        let server = super::super::host_fixture::Server::new();
        let pulls = "/repos/example/project/pulls";
        server.respond_path(&format!("POST {pulls}"), 201, pull(9));
        let call = |step: &str, hold: bool| {
            let mut reply = json!({"ok": true});
            after_done_with(&repo, &st, step, hold, &mut reply, |_| {
                (Ok("feat(core): early".into()), Ok(host(&server)))
            });
            reply
        };
        // No draft while mutation is open, or while the owner holds the pull request.
        assert!(call("mutation", false).get("earlyDraft").is_none());
        assert!(call("review", true).get("earlyDraft").is_none());
        let reply = call("review", false);
        assert_eq!(reply["earlyDraft"]["ok"], true, "{reply}");
        assert_eq!(reply["earlyDraft"]["number"], 9, "{reply}");
        let dir = crate::state::run_dir(&repo.common_dir, &st.run);
        assert_eq!(super::super::opened_draft(&dir).map(|p| p.number), Some(9));
        assert_eq!(
            super::super::artifacts::open_pull(&dir).map(|p| p.0),
            Some(9)
        );
        // The core pushed the run branch at HEAD and opened a draft against main.
        let head = git(&repo.top, &["rev-parse", "HEAD"]);
        let origin = repo.top.join(".git/origin.git");
        assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), head);
        let bodies = server.bodies.lock().unwrap().clone();
        let created = bodies.iter().find(|b| b["head"] == "change").unwrap();
        assert_eq!(created["draft"], true, "{created}");
        assert_eq!(created["base"], "main", "{created}");
        assert_eq!(created["title"], "feat(core): early", "{created}");
        // One try per run: a later review step opens nothing new.
        let before = server.requests.lock().unwrap().len();
        assert!(call("second-opinion", false).get("earlyDraft").is_none());
        assert_eq!(server.requests.lock().unwrap().len(), before);
    }

    #[test]
    fn a_title_or_host_failure_opens_no_draft_and_never_blocks() {
        let rows: &[(&str, bool, bool)] = &[
            ("title breaks the pattern", false, true),
            ("no token", true, false),
        ];
        for (name, title_ok, host_ok) in rows {
            let (_scratch, repo, st) = run_repo("early-draft-skip");
            let server = super::super::host_fixture::Server::new();
            let mut reply = json!({"ok": true});
            after_done_with(&repo, &st, "review", false, &mut reply, |_| {
                (
                    if *title_ok {
                        Ok("feat: x".into())
                    } else {
                        Err("no match.".into())
                    },
                    if *host_ok {
                        Ok(host(&server))
                    } else {
                        Err(Refusal::new("plan-review-host", "No token.", "Log in."))
                    },
                )
            });
            assert_eq!(reply["ok"], true, "{name}: {reply}");
            assert_eq!(reply["earlyDraft"]["ok"], false, "{name}: {reply}");
            assert!(server.requests.lock().unwrap().is_empty(), "{name}");
            let dir = crate::state::run_dir(&repo.common_dir, &st.run);
            assert!(super::super::opened_draft(&dir).is_none(), "{name}");
            assert!(caveat(&dir).is_some(), "{name}");
        }
    }

    #[test]
    fn the_interim_title_follows_the_title_pattern_and_has_no_skip_marker() {
        let tokens = vec!["[deploy skip]".to_string()];
        let rows: &[(&str, Option<&str>, Option<&str>, bool)] = &[
            ("plain title", Some("feat(core): open drafts"), None, true),
            (
                "matches the pattern",
                Some("feat(core): open drafts"),
                Some("^(feat|fix)"),
                true,
            ),
            (
                "breaks the pattern",
                Some("Open drafts"),
                Some("^(feat|fix)"),
                false,
            ),
            ("no title", None, None, false),
            ("blank title", Some("  "), None, false),
            ("built-in marker", Some("fix: x [skip ci]"), None, false),
            (
                "configured marker",
                Some("fix: x [deploy skip]"),
                None,
                false,
            ),
            ("invalid pattern", Some("fix: x"), Some("("), false),
        ];
        for (name, title, pattern, ok) in rows {
            assert_eq!(
                interim_title(*title, *pattern, &tokens).is_ok(),
                *ok,
                "{name}"
            );
        }
    }
}
