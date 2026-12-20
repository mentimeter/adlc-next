//! Pull request artifacts (contract §6, "`pull-request`: artifacts").
//!
//! The core renders each artifact itself and publishes it with
//! `PUT /repos/{repo}/pulls/{number}/artifacts/{name}`, tied to a commit. Publishing is best
//! effort: GitHub keeps artifacts in a preview that each reader turns on. A failed call never
//! blocks a step. The core then keeps the page in the run folder and names the command that
//! publishes it by hand. After a publish, the core links the artifact from one line near the
//! top of the pull request description, best effort too.
use super::PullRequests;
use crate::refusal::Refusal;
use crate::settings::ArtifactsLevel;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The run-folder directory that keeps each rendered artifact.
pub(crate) const DIR: &str = "artifacts";
/// The artifact type of an HTML page.
const HTML: &str = "embedded_html";

/// The state field that holds the level that `start` set for one run.
pub(crate) const RUN_LEVEL_FIELD: &str = "pullRequestArtifacts";

/// The artifacts level of the run in `dir`: the level that `start` set for the run, else the
/// personal value, else the run base's (contract §6, "`pull-request`: artifacts").
pub(crate) fn level(
    top: &Path,
    dir: &Path,
    personal: Option<ArtifactsLevel>,
    eval: bool,
) -> Result<ArtifactsLevel, Refusal> {
    if eval {
        return Ok(ArtifactsLevel::Off);
    }
    let state: Value = std::fs::read(dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let run = state[RUN_LEVEL_FIELD]
        .as_str()
        .and_then(ArtifactsLevel::parse);
    if run.is_some() || personal.is_some() {
        return crate::settings::run_artifacts(top, run, personal, eval, None);
    }
    let base = super::run_base_config(top, dir, &state)?;
    crate::settings::run_artifacts(top, None, None, eval, base.as_ref())
}

/// Whether the run in `dir` publishes any artifact: its level is not `off`.
pub(crate) fn enabled(
    top: &Path,
    dir: &Path,
    personal: Option<ArtifactsLevel>,
    eval: bool,
) -> Result<bool, Refusal> {
    Ok(level(top, dir, personal, eval)? != ArtifactsLevel::Off)
}

/// Whether the run report of a run at `level` holds its detail sections: `every` always does,
/// `complex` and `most` only when the report shows an exception. The report itself goes out on
/// every run (contract §6, "`pull-request`: artifacts").
pub(crate) fn wants_run_report(level: ArtifactsLevel, report: &super::run_report::Report) -> bool {
    match level {
        ArtifactsLevel::Off => false,
        ArtifactsLevel::Complex | ArtifactsLevel::Most => !report.exceptions().is_empty(),
        ArtifactsLevel::Every => true,
    }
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

/// `html` with a space after each `href` value that a `>` follows directly. GitHub refuses an
/// artifact with a URL that has no space within 150 characters of its start, because Markdown
/// could read it as a long link, also in HTML. A link's text and the text after it often
/// continue the URL without a space (contract §6, "`pull-request`: artifacts").
pub(crate) fn space_after_links(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;
    while let Some(at) = rest.find("href=\"") {
        let value = at + "href=\"".len();
        let Some(len) = rest[value..].find('"') else {
            break;
        };
        let end = value + len + 1;
        out.push_str(&rest[..end]);
        if rest[end..].starts_with('>') {
            out.push(' ');
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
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
    let html = &space_after_links(html);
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
                let link = format!("{url}/artifacts/{artifact}");
                record["number"] = json!(artifact);
                record["url"] = json!(link);
                match link_in_description(host, number, name, &link) {
                    Ok(Some(changed)) => {
                        record["descriptionLink"] =
                            json!(if changed { "written" } else { "present" });
                    }
                    Ok(None) => {}
                    Err(error) => {
                        record["descriptionLink"] = json!("failed");
                        record["descriptionReason"] = json!(error.message);
                    }
                }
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

/// The start of the description line that links artifact `name`: its emoji and its label.
/// The run report has none: the ADLC block links it.
fn link_start(name: &str) -> Option<&'static str> {
    match name {
        super::tour::NAME => Some("- 🗺️ [Visual code tour]("),
        super::visual_report::NAME => Some("- 🖼️ [Visual diff]("),
        _ => None,
    }
}

/// The URL of artifact `name` that the run's `pull-request.json` records as published for
/// `commit`.
pub(crate) fn published_url(dir: &Path, name: &str, commit: &str) -> Option<String> {
    recorded(dir)
        .into_iter()
        .find(|record| {
            record["name"] == name && record["commit"] == commit && record["status"] == "published"
        })
        .and_then(|record| record["url"].as_str().map(str::to_owned))
}

/// Make the description of pull request `number` link artifact `name` at `url`. `Ok(None)`
/// when the artifact has no link line, else whether the description changed.
fn link_in_description(
    host: &dyn PullRequests,
    number: u64,
    name: &str,
    url: &str,
) -> Result<Option<bool>, Refusal> {
    let Some(start) = link_start(name) else {
        return Ok(None);
    };
    let body = host.description(number)?;
    let wanted = with_link(&body, start, &format!("{start}{url})."));
    if wanted == body {
        return Ok(Some(false));
    }
    host.set_description(number, &wanted)?;
    Ok(Some(true))
}

/// `body` with the link line `line`, whose start is `start`. The line replaces an earlier line
/// with the same start. Else it goes after the other link lines, else after the first
/// paragraph of the first section, else at the top. The rest of `body` does not change.
pub(crate) fn with_link(body: &str, start: &str, line: &str) -> String {
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<&str> = body.split(newline).collect();
    if let Some(at) = lines.iter().position(|text| text.starts_with(start)) {
        lines[at] = line;
        return lines.join(newline);
    }
    let starts: Vec<&str> = [super::tour::NAME, super::visual_report::NAME]
        .into_iter()
        .filter_map(link_start)
        .collect();
    let other = lines
        .iter()
        .rposition(|text| starts.iter().any(|start| text.starts_with(start)));
    if let Some(at) = other {
        lines.insert(at + 1, line);
        return lines.join(newline);
    }
    if body.trim().is_empty() {
        return line.to_owned();
    }
    let Some(first) = lines
        .iter()
        .position(|text| !text.trim().is_empty() && !super::body::is_heading(text))
        .filter(|&at| super::body::is_prose(lines[at]))
    else {
        lines.splice(0..0, [line, ""]);
        return lines.join(newline);
    };
    let end = (first..lines.len())
        .take_while(|&at| super::body::is_prose(lines[at]))
        .last()
        .unwrap_or(first);
    // A list right after the paragraph takes the line as its first item.
    let list = (end + 1..lines.len().min(end + 3))
        .find(|&at| !lines[at].trim().is_empty())
        .filter(|&at| lines[at].starts_with("- "));
    match list {
        Some(at) => lines.insert(at, line),
        None if lines
            .get(end + 1)
            .is_some_and(|next| !next.trim().is_empty()) =>
        {
            lines.splice(end + 1..end + 1, ["", line, ""]);
        }
        None => {
            lines.splice(end + 1..end + 1, ["", line]);
        }
    }
    lines.join(newline)
}

/// Publish each artifact of the run in `dir` at `commit` on pull request `pull`, at `level`:
/// the run report always, with its detail sections when the level wants them, then, when the
/// level is not `off`, the visual diff when the run's visual check found a shot that is not
/// `same`, and the tour that the run keeps for the commit. Returns the record of each attempt.
pub(crate) fn publish_all(
    top: &Path,
    dir: &Path,
    run: &str,
    level: ArtifactsLevel,
    host: &dyn PullRequests,
    pull: (u64, &str),
    commit: &str,
) -> Vec<Value> {
    let mut records = vec![publish_run_report(top, dir, run, level, host, pull, commit)];
    if level == ArtifactsLevel::Off {
        return records;
    }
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

/// Publish the run report of the run in `dir` at `commit` on pull request `pull`. `level`
/// decides whether it holds the detail sections (see [`wants_run_report`]).
pub(crate) fn publish_run_report(
    top: &Path,
    dir: &Path,
    run: &str,
    level: ArtifactsLevel,
    host: &dyn PullRequests,
    pull: (u64, &str),
    commit: &str,
) -> Value {
    let mut report = super::run_report::Report::read(top, dir, run, commit);
    report.pull_url = Some(pull.1.to_owned());
    report.detail = wants_run_report(level, &report);
    publish(
        dir,
        host,
        pull,
        super::run_report::NAME,
        &report.render(),
        Some(commit),
    )
}

/// The pull request that is already open on the run's branch before `pull-request`: the
/// one that team review opened or commented on, the early draft before review, or the one of a
/// retroactive run.
pub(crate) fn open_pull(dir: &Path) -> Option<(u64, String)> {
    if let Some(pull) = crate::team_review::stored(dir).and_then(|review| review.pull()) {
        return Some(pull);
    }
    if let Some(pull) = super::early_draft::pull(dir) {
        return Some((pull.number, pull.url));
    }
    let state: Value = serde_json::from_slice(&std::fs::read(dir.join("state.json")).ok()?).ok()?;
    let pull = &state["retroactive"]["owner"]["pullRequest"];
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
    fn a_link_ends_in_a_space_so_github_accepts_the_page() {
        let url = format!("https://example.com/{}", "a".repeat(120));
        for (html, expected) in [
            (
                format!("<a href=\"{url}\">label</a>text"),
                format!("<a href=\"{url}\" >label</a>text"),
            ),
            (
                format!("<a class=\"x\" href=\"{url}\" title=\"t\">l</a>"),
                format!("<a class=\"x\" href=\"{url}\" title=\"t\">l</a>"),
            ),
            ("<p>no links</p>".into(), "<p>no links</p>".into()),
            ("<a href=\"open".into(), "<a href=\"open".into()),
        ] {
            let spaced = space_after_links(&html);
            assert_eq!(spaced, expected);
            // Every URL has a space within 150 characters of its start.
            for (at, _) in spaced.match_indices("https://") {
                let window: String = spaced[at..].chars().take(150).collect();
                assert!(
                    window.contains(char::is_whitespace) || window.len() < 150,
                    "{spaced}"
                );
            }
        }
    }

    #[test]
    fn the_level_reads_the_run_then_personal_then_base_and_never_runs_in_eval() {
        use ArtifactsLevel::{Complex, Every, Most, Off};
        let top = crate::testutil::temp_repo("artifacts-setting");
        let dir = top.join(".git/no-run");
        std::fs::create_dir_all(&dir).unwrap();
        // (name, run level in state, personal, eval, expected)
        for (name, run, personal, eval, expected) in [
            ("default", None, None, false, Off),
            ("personal complex", None, Some(Complex), false, Complex),
            ("personal off", None, Some(Off), false, Off),
            ("run wins", Some("every"), Some(Off), false, Every),
            ("run alone", Some("most"), None, false, Most),
            ("eval", Some("every"), Some(Every), true, Off),
        ] {
            let state = run.map_or(json!({}), |level| json!({RUN_LEVEL_FIELD: level}));
            std::fs::write(dir.join("state.json"), state.to_string()).unwrap();
            assert_eq!(
                level(&top, &dir, personal, eval).unwrap(),
                expected,
                "{name}"
            );
            assert_eq!(
                enabled(&top, &dir, personal, eval).unwrap(),
                expected != Off,
                "{name}"
            );
        }
        for (name, personal, base, expected) in [
            ("base most", None, Some("most"), Most),
            ("personal wins", Some(Off), Some("every"), Off),
            ("base off", None, Some("off"), Off),
            ("no base", None, None, Off),
        ] {
            let config = base.map(|level| json!({"pullRequest": {"artifacts": level}}));
            assert_eq!(
                crate::settings::run_artifacts(&top, None, personal, false, config.as_ref())
                    .unwrap(),
                expected,
                "{name}"
            );
        }
        crate::testutil::git(
            &top,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:example/project.git",
            ],
        )
        .unwrap();
        for (name, run, personal, eval, base, expected) in [
            ("GitHub default", None, None, false, None, Complex),
            ("base off on GitHub", None, None, false, Some("off"), Off),
            (
                "base every on GitHub",
                None,
                None,
                false,
                Some("every"),
                Every,
            ),
            (
                "personal wins base",
                None,
                Some(Most),
                false,
                Some("off"),
                Most,
            ),
            (
                "run wins personal",
                Some(Off),
                Some(Every),
                false,
                Some("most"),
                Off,
            ),
            (
                "eval wins all",
                Some(Every),
                Some(Every),
                true,
                Some("every"),
                Off,
            ),
        ] {
            let config = base.map(|level| json!({"pullRequest": {"artifacts": level}}));
            assert_eq!(
                crate::settings::run_artifacts(&top, run, personal, eval, config.as_ref()).unwrap(),
                expected,
                "{name}"
            );
            if run.is_none() && base.is_none() {
                std::fs::write(dir.join("state.json"), "{}").unwrap();
                assert_eq!(
                    level(&top, &dir, personal, eval).unwrap(),
                    expected,
                    "{name}"
                );
            }
        }
        assert_eq!(
            crate::settings::run_diagram(None, None, false, None).unwrap(),
            Off
        );
    }

    #[test]
    fn the_run_report_waits_for_an_exception_below_every() {
        use super::super::run_report::{ChangedFile, Report};
        use ArtifactsLevel::{Complex, Every, Most, Off};
        let file = |planned| ChangedFile {
            path: "src/a.rs".into(),
            lines: Some((1, 0)),
            planned,
        };
        let plain = Report {
            files: vec![file(true)],
            steps: vec![("build".into(), "pass".into())],
            findings: Some(json!({"followUps": [{"id": "R1"}]})),
            ..Report::default()
        };
        // (name, change to the plain report, published at off, complex, most, every)
        for (name, change, wanted) in [
            (
                "plain",
                Box::new(|_: &mut Report| {}) as Box<dyn Fn(&mut Report)>,
                [false, false, false, true],
            ),
            (
                "unplanned file",
                Box::new(|r: &mut Report| r.files.push(file(false))),
                [false, true, true, true],
            ),
            (
                "step not passed",
                Box::new(|r: &mut Report| {
                    r.steps.push(("mutation".into(), "needs attention".into()))
                }),
                [false, true, true, true],
            ),
            (
                "caveat",
                Box::new(|r: &mut Report| r.caveats.push("The visual check did not run.".into())),
                [false, true, true, true],
            ),
            (
                "unfixed finding",
                Box::new(|r: &mut Report| r.findings = Some(json!({"notFixed": [{"id": "R2"}]}))),
                [false, true, true, true],
            ),
            (
                "disputed finding",
                Box::new(|r: &mut Report| r.findings = Some(json!({"disputed": [{"id": "R3"}]}))),
                [false, true, true, true],
            ),
            (
                "surviving mutant",
                Box::new(|r: &mut Report| r.mutants.push(json!({"path": "src/a.rs", "line": 1}))),
                [false, true, true, true],
            ),
        ] {
            let mut report = plain.clone();
            change(&mut report);
            let found = [Off, Complex, Most, Every].map(|level| wants_run_report(level, &report));
            assert_eq!(found, wanted, "{name}");
        }
    }
}
