//! Pull request artifacts (contract §6, "`pull-request`: artifacts").
//!
//! The core renders each artifact itself and publishes it with
//! `PUT /repos/{repo}/pulls/{number}/artifacts/{name}`, tied to a commit. Publishing is best
//! effort: GitHub keeps artifacts in a preview that each reader turns on. A failed call never
//! blocks a step. The core then keeps the page in the run folder and names the command that
//! publishes it by hand. The core never edits the pull request description for an artifact.
use super::PullRequests;
use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The run-folder directory that keeps each rendered artifact.
pub(crate) const DIR: &str = "artifacts";
/// The artifact type of an HTML page.
const HTML: &str = "embedded_html";

/// Whether the run in `dir` publishes artifacts: the personal value, else the run base's.
pub(crate) fn enabled(
    top: &Path,
    dir: &Path,
    personal: Option<bool>,
    eval: bool,
) -> Result<bool, Refusal> {
    if eval {
        return Ok(false);
    }
    if personal.is_some() {
        return crate::settings::run_artifacts(personal, eval, None);
    }
    let state: Value = std::fs::read(dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let base = super::run_base_config(top, dir, &state)?;
    crate::settings::run_artifacts(personal, eval, base.as_ref())
}

/// The HTTP status in a GitHub client error, such as 404, when it names one.
fn status_of(message: &str) -> Option<u16> {
    message
        .split("HTTP ")
        .nth(1)?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

/// Why a status refused the artifact, in plain words.
fn reason_for(message: &str) -> String {
    match status_of(message) {
        Some(404) => "GitHub did not find the artifact endpoint. Pull request artifacts are a preview; the token's account may need to turn it on under Feature preview.".into(),
        Some(401 | 403) => "The GitHub token may not write pull request artifacts.".into(),
        Some(409) => "An artifact of another type has this name.".into(),
        Some(422) => "GitHub refused the artifact as not valid.".into(),
        Some(429) => "GitHub throttles artifact writes now.".into(),
        _ => message.to_owned(),
    }
}

/// Keep `html` in the run folder as `<name>.html`, then publish it as artifact `name` on
/// pull request `number`, tied to `commit` when one is given. Returns the record of the
/// attempt, which never fails the caller: `status` is `published` or `saved`.
pub(crate) fn publish(
    dir: &Path,
    host: &dyn PullRequests,
    pull: (u64, &str),
    name: &str,
    html: &str,
    commit: Option<&str>,
) -> Value {
    let (number, url) = pull;
    let folder = dir.join(DIR);
    let file: PathBuf = folder.join(format!("{name}.html"));
    let saved = std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(&file, html))
        .is_ok();
    let shown = crate::path_text::run_path(&file).display().to_string();
    let mut record = json!({"name": name, "commit": commit, "file": shown});
    let mut body = json!({"type": HTML, "body": html});
    if let Some(commit) = commit {
        body["commit_oid"] = json!(commit);
    }
    match host.put_artifact(number, name, &body) {
        Ok(answer) => {
            record["status"] = json!("published");
            if let Some(artifact) = answer["number"].as_u64() {
                record["number"] = json!(artifact);
                record["url"] = json!(format!("{url}/artifacts/{artifact}"));
            }
        }
        Err(error) => {
            record["status"] = json!("saved");
            record["reason"] = json!(reason_for(&error.message));
            if saved {
                let commit =
                    commit.map_or_else(|| "--commit ''".into(), |c| format!("--commit {c}"));
                record["command"] = json!(format!(
                    "gh pr-artifact publish {url} --name {name} {commit} {shown}"
                ));
            }
        }
    }
    let mut event = record.clone();
    event["event"] = json!("pull-request-artifact");
    event["pullRequest"] = json!(number);
    let _ = crate::state::append_log(dir, &event);
    record
}

/// Publish each artifact of the run in `dir` at `commit` on pull request `pull`: the run
/// report, and the visual diff when the run's visual check found a shot that is not `same`.
/// Returns the record of each attempt.
pub(crate) fn publish_all(
    top: &Path,
    dir: &Path,
    run: &str,
    host: &dyn PullRequests,
    pull: (u64, &str),
    commit: &str,
) -> Vec<Value> {
    let mut records = vec![publish_run_report(top, dir, run, host, pull, commit)];
    if let Some(page) = super::visual_report::VisualPage::read(top, dir, run) {
        records.push(publish(
            dir,
            host,
            pull,
            super::visual_report::NAME,
            &page.render(),
            Some(commit),
        ));
    }
    if let Some(html) = super::tour::render_for(top, dir, commit) {
        records.push(publish(
            dir,
            host,
            pull,
            super::tour::NAME,
            &html,
            Some(commit),
        ));
    }
    records
}

/// Publish the run report of the run in `dir` at `commit` on pull request `pull`.
pub(crate) fn publish_run_report(
    top: &Path,
    dir: &Path,
    run: &str,
    host: &dyn PullRequests,
    pull: (u64, &str),
    commit: &str,
) -> Value {
    let html = super::run_report::Report::read(top, dir, run, commit).render();
    publish(
        dir,
        host,
        pull,
        super::run_report::NAME,
        &html,
        Some(commit),
    )
}

/// The pull request that is already open on the run's branch before `pull-request`: the
/// one that team review opened or commented on, or the one of existing work.
pub(crate) fn open_pull(dir: &Path) -> Option<(u64, String)> {
    if let Some(pull) = crate::team_review::stored(dir).and_then(|review| review.pull()) {
        return Some(pull);
    }
    let state: Value = serde_json::from_slice(&std::fs::read(dir.join("state.json")).ok()?).ok()?;
    let pull = &state["existingWork"]["owner"]["pullRequest"];
    Some((pull["number"].as_u64()?, pull["url"].as_str()?.to_owned()))
}

/// Publish the visual diff right after the visual check, when a pull request is already open
/// on the run's branch. The commit may not be on the host yet, so the version is tied to no
/// commit; `pull-request` publishes it again, tied to the certified commit.
pub(crate) fn publish_visual_early(top: &Path, dir: &Path, run: &str, eval: bool) {
    let personal = crate::settings::Settings::load_for_run(eval)
        .ok()
        .and_then(|settings| settings.pull_request_artifacts);
    if !enabled(top, dir, personal, eval).unwrap_or(false) {
        return;
    }
    let Some((number, url)) = open_pull(dir) else {
        return;
    };
    let Some(page) = super::visual_report::VisualPage::read(top, dir, run) else {
        return;
    };
    let Ok(host) = super::GitHubPullRequests::from_env(top) else {
        return;
    };
    publish(
        dir,
        &host,
        (number, &url),
        super::visual_report::NAME,
        &page.render(),
        None,
    );
}

/// The artifact records that the run's `pull-request.json` holds.
pub(crate) fn recorded(dir: &Path) -> Vec<Value> {
    std::fs::read(dir.join("pull-request.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|record| record["artifacts"].as_array().cloned())
        .unwrap_or_default()
}

/// The published URL, or the reason and the command, of each record, as one notice.
pub(crate) fn notice(records: &[Value]) -> Option<String> {
    let lines: Vec<String> = records
        .iter()
        .map(|record| {
            let name = record["name"].as_str().unwrap_or("artifact");
            match (record["url"].as_str(), record["command"].as_str()) {
                (Some(url), _) => format!("Artifact `{name}`: {url}"),
                (None, Some(command)) => format!(
                    "Artifact `{name}` was not published: {} To publish it by hand, run `{command}`.",
                    record["reason"].as_str().unwrap_or("GitHub refused it.")
                ),
                (None, None) if record["status"] == "published" => {
                    format!("Artifact `{name}` was published.")
                }
                (None, None) => format!(
                    "Artifact `{name}` was not published: {}",
                    record["reason"].as_str().unwrap_or("GitHub refused it.")
                ),
            }
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_names_its_cause() {
        for (message, cause) in [
            (
                "GitHub returned HTTP 404; check access and retry.",
                "preview",
            ),
            ("GitHub returned HTTP 403; check access and retry.", "token"),
            (
                "GitHub returned HTTP 409; check access and retry.",
                "another type",
            ),
            (
                "GitHub request failed; check access and retry.",
                "request failed",
            ),
        ] {
            assert!(reason_for(message).contains(cause), "{message}");
        }
    }

    #[test]
    fn the_setting_reads_personal_then_base_and_never_runs_in_eval() {
        let top = crate::testutil::temp_repo("artifacts-setting");
        let dir = top.join(".git/no-run");
        for (name, personal, eval, expected) in [
            ("default", None, false, false),
            ("personal on", Some(true), false, true),
            ("personal off", Some(false), false, false),
            ("eval", Some(true), true, false),
        ] {
            assert_eq!(
                enabled(&top, &dir, personal, eval).unwrap(),
                expected,
                "{name}"
            );
        }
        for (name, personal, base, expected) in [
            ("base on", None, Some(true), true),
            ("personal wins", Some(false), Some(true), false),
            ("base off", None, Some(false), false),
        ] {
            let config = base.map(|on| json!({"pullRequest": {"artifacts": on}}));
            assert_eq!(
                crate::settings::run_artifacts(personal, false, config.as_ref()).unwrap(),
                expected,
                "{name}"
            );
        }
    }
}
