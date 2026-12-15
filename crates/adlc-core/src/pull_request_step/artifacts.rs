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
/// pull request `number`, tied to `commit`. Returns the record of the attempt, which never
/// fails the caller: `status` is `published` or `saved`.
pub(crate) fn publish(
    dir: &Path,
    host: &dyn PullRequests,
    pull: (u64, &str),
    name: &str,
    html: &str,
    commit: &str,
) -> Value {
    let (number, url) = pull;
    let folder = dir.join(DIR);
    let file: PathBuf = folder.join(format!("{name}.html"));
    let saved = std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(&file, html))
        .is_ok();
    let shown = crate::path_text::run_path(&file).display().to_string();
    let mut record = json!({"name": name, "commit": commit, "file": shown});
    let body = json!({"type": HTML, "body": html, "commit_oid": commit});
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
                record["command"] = json!(format!(
                    "gh pr-artifact publish {url} --name {name} --commit {commit} {shown}"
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

/// Publish the run report of the run in `dir` at `commit` on pull request `pull`, when the
/// run publishes artifacts. Returns the record of each attempt.
pub(crate) fn publish_run_report(
    top: &Path,
    dir: &Path,
    run: &str,
    host: &dyn PullRequests,
    pull: (u64, &str),
    commit: &str,
) -> Vec<Value> {
    let html = super::run_report::Report::read(top, dir, run, commit).render();
    vec![publish(
        dir,
        host,
        pull,
        super::run_report::NAME,
        &html,
        commit,
    )]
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
