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

/// The longest run of text from the start of a URL that GitHub takes without a space.
const URL_RUN: usize = 150;

/// Why GitHub's content filter would refuse `html`, or `None` when no rule of it applies.
/// The filter reads an artifact as Markdown, also when it is HTML, and refuses what could
/// load an external image or hide a long link (contract §6, "`pull-request`: artifacts").
pub(crate) fn host_filter_problem(html: &str) -> Option<String> {
    for (at, _) in html.match_indices("://") {
        let start = html[..at]
            .rfind(|c: char| !c.is_ascii_alphanumeric())
            .map_or(0, |i| i + 1);
        let run: String = html[start..].chars().take(URL_RUN).collect();
        if run.chars().count() == URL_RUN && !run.contains(char::is_whitespace) {
            let shown: String = run.chars().take(60).collect();
            return Some(format!(
                "the URL that starts \"{shown}\" has no space within {URL_RUN} characters"
            ));
        }
    }
    for text in ["![", "](", "]:"] {
        if html.contains(text) {
            return Some(format!(
                "the page holds \"{text}\", which Markdown reads as part of a link or an image"
            ));
        }
    }
    for (at, _) in html.match_indices("<img") {
        let tag = html[at..].split_inclusive('>').next().unwrap_or_default();
        if tag.contains(['\n', '&']) {
            return Some("an <img> tag spans lines or holds \"&\"".into());
        }
    }
    None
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
    let answer = match host_filter_problem(html) {
        Some(problem) => Err(format!(
            "GitHub's content filter would refuse the page: {problem}. Nothing was sent."
        )),
        None => host
            .put_artifact(number, name, &body)
            .map_err(|error| reason_for(&error.message)),
    };
    match answer {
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
        Err(reason) => {
            record["status"] = json!("saved");
            record["reason"] = json!(reason);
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

/// The pages of the run in `dir` at `commit`, in the order they go out: the run report, then
/// at a level above `off` the visual diff and the code tour when the run has them.
fn pages(
    top: &Path,
    dir: &Path,
    run: &str,
    level: ArtifactsLevel,
    commit: &str,
) -> Vec<(&'static str, String)> {
    let mut report = super::run_report::Report::read(top, dir, run, commit);
    report.detail = wants_run_report(level, &report);
    let mut pages = vec![(super::run_report::NAME, report.render())];
    if level == ArtifactsLevel::Off {
        return pages;
    }
    if let Some(page) = super::visual_report::VisualPage::read(top, dir, run) {
        pages.push((super::visual_report::NAME, page.render()));
    }
    if let Some(html) = super::tour::render_for(top, dir, commit) {
        pages.push((super::tour::NAME, html));
    }
    pages
}

/// Publish the pages of the run in `dir` at `commit` on pull request `pull` (see [`pages`]).
pub(crate) fn publish_all(
    top: &Path,
    dir: &Path,
    run: &str,
    level: ArtifactsLevel,
    host: &dyn PullRequests,
    pull: (u64, &str),
    commit: &str,
) -> Vec<Value> {
    pages(top, dir, run, level, commit)
        .into_iter()
        .map(|(name, html)| publish(dir, host, pull, name, &html, Some(commit)))
        .collect()
}

/// Whether `adlc-next artifacts --publish` may write the pull request description.
pub(crate) enum Consent<'a> {
    /// `--yes`: write it.
    Given,
    /// Ask the person at the terminal. The function shows the question and returns the answer.
    Ask(&'a mut dyn FnMut(&str) -> bool),
    /// No terminal and no `--yes`: leave it.
    Missing,
}

/// The question before the description changes.
fn description_question(number: u64) -> String {
    format!(
        "Rewrite the ADLC block in the description of pull request #{number} so it links the run report? [y/N] "
    )
}

/// `adlc-next artifacts`: write the pages of the selected run again from its records, into
/// its run folder. With `publish`, also publish them on the pull request that the run's
/// `pull-request.json` records, and keep their records there. With `consent`, it then writes
/// the ADLC block of the description again, so it links the run report (contract §6,
/// "`pull-request`: artifacts").
pub(crate) fn rebuild(
    cwd: &Path,
    run_id: Option<&str>,
    publish: bool,
    consent: Consent,
) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    let run = crate::feedback::select(&repo.common_dir, repo.branch.as_deref(), run_id)?;
    let dir = crate::state::run_dir(&repo.common_dir, &run.run);
    let record: Option<Value> = std::fs::read(dir.join("pull-request.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let pull = record.as_ref().and_then(|record| {
        Some((
            record["number"].as_u64()?,
            record["url"].as_str()?.to_owned(),
        ))
    });
    // The pages describe the commit that the pull request step checked, else the checkout.
    let commit = match record
        .as_ref()
        .and_then(|record| record["headSha"].as_str())
    {
        Some(head) if super::valid_commit(head) => head.to_owned(),
        _ => crate::statements::head(&repo).map_err(|_| {
            Refusal::new(
                "no-commit",
                "The checkout has no commit for the pages to describe.",
                "Commit the change, then run adlc-next artifacts again.",
            )
        })?,
    };
    let personal = crate::settings::Settings::load_for_run(false)
        .ok()
        .and_then(|settings| settings.pull_request_artifacts);
    let level = level(&repo.top, &dir, personal, false)?;
    let records = if publish {
        let (Some(mut record), Some((number, url))) = (record, pull) else {
            return Err(Refusal::new(
                "no-pull-request",
                format!("Run {} has no checked pull request.", run.run),
                "Finish the run's pull-request step first, or omit --publish to write the pages into the run folder.",
            ));
        };
        let host = super::GitHubPullRequests::from_env(&repo.top)?;
        let mut records = publish_all(
            &repo.top,
            &dir,
            &run.run,
            level,
            &host,
            (number, &url),
            &commit,
        );
        if let Some(at) = records
            .iter()
            .position(|r| r["name"] == super::run_report::NAME && r["url"].is_string())
        {
            let link = records[at]["url"].as_str().unwrap_or_default().to_owned();
            let (status, reason) = link_report(
                &repo.top, &dir, &run.run, &host, number, &commit, &link, consent,
            );
            records[at]["descriptionLink"] = json!(status);
            if let Some(reason) = reason {
                records[at]["descriptionReason"] = json!(reason);
            }
        }
        // Keep the earlier records of pages that this call did not write.
        let mut kept: Vec<Value> = record["artifacts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|old| records.iter().all(|new| new["name"] != old["name"]))
            .cloned()
            .collect();
        kept.extend(records.iter().cloned());
        record["artifacts"] = json!(kept);
        std::fs::write(dir.join("pull-request.json"), format!("{record}\n")).map_err(|_| {
            Refusal::new(
                "run-folder-unwritable",
                "The core could not write pull-request.json in the run folder.",
                "Make the run folder writable, then run adlc-next artifacts --publish again.",
            )
        })?;
        records
    } else {
        let folder = dir.join(DIR);
        pages(&repo.top, &dir, &run.run, level, &commit)
            .into_iter()
            .map(|(name, html)| {
                let html = space_after_links(&html);
                let file = folder.join(format!("{name}.html"));
                std::fs::create_dir_all(&folder)
                    .and_then(|()| std::fs::write(&file, &html))
                    .map_err(|_| {
                        Refusal::new(
                            "run-folder-unwritable",
                            format!("The core could not write {name}.html in the run folder."),
                            "Make the run folder writable, then run adlc-next artifacts again.",
                        )
                    })?;
                let mut record = json!({
                    "name": name,
                    "file": crate::path_text::run_path(&file).display().to_string(),
                });
                if let Some(problem) = host_filter_problem(&html) {
                    record["problem"] = json!(format!(
                        "GitHub's content filter would refuse the page: {problem}."
                    ));
                }
                Ok(record)
            })
            .collect::<Result<Vec<_>, Refusal>>()?
    };
    let unconfirmed = records
        .iter()
        .any(|record| record["descriptionLink"] == "not-confirmed");
    let next = if unconfirmed {
        "Each published page has its URL. The description still needs the link to the run report: run adlc-next artifacts --publish --yes, or run it in a terminal and confirm."
    } else if publish {
        "Each published page has its URL."
    } else {
        "Open each file to read the page. Run adlc-next artifacts --publish to publish the pages on the run's pull request."
    };
    Ok(json!({
        "ok": true,
        "run": run.run,
        "commit": commit,
        "level": level.as_str(),
        "artifacts": records,
        "next": next,
    }))
}

/// Write the ADLC block of the description of pull request `number` again, so it links the
/// run report at `link`, when `consent` allows. Returns the `descriptionLink` status:
/// `present`, `written`, `not-confirmed` or `failed`, with the reason of a failure.
#[allow(clippy::too_many_arguments)]
fn link_report(
    top: &Path,
    dir: &Path,
    run: &str,
    host: &dyn PullRequests,
    number: u64,
    commit: &str,
    link: &str,
    consent: Consent,
) -> (&'static str, Option<String>) {
    let wanted = host.description(number).and_then(|body| {
        let checks = crate::build_steps::held_checks_in(top, dir, run);
        let wanted = super::guide::body_with_footer(
            top,
            dir,
            run,
            Some(commit),
            &body,
            false,
            &checks,
            Some(link),
        )?;
        Ok((!super::follow_ups::same_body(&wanted, &body)).then_some(wanted))
    });
    let wanted = match wanted {
        Ok(Some(wanted)) => wanted,
        Ok(None) => return ("present", None),
        Err(error) => return ("failed", Some(error.message)),
    };
    let allowed = match consent {
        Consent::Given => true,
        Consent::Ask(ask) => ask(&description_question(number)),
        Consent::Missing => false,
    };
    if !allowed {
        return ("not-confirmed", None);
    }
    match host.set_description(number, &wanted) {
        Ok(()) => ("written", None),
        Err(error) => ("failed", Some(error.message)),
    }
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
    fn the_description_changes_only_after_a_yes() {
        let repo = crate::testutil::temp_repo("artifacts-consent");
        let dir = repo.join(".git/adlc-run");
        std::fs::create_dir_all(&dir).unwrap();
        let link = "https://github.com/example/project/pull/7/artifacts/3";
        // (answer, description status, writes)
        for (answer, status, writes) in [(false, "not-confirmed", 0), (true, "written", 1)] {
            let server = crate::pull_request_step::host_fixture::Server::new();
            server.respond_path(
                "/repos/example/project/pulls/7",
                200,
                json!({"number": 7, "body": "Adds a greeting."}),
            );
            let host = super::super::GitHubPullRequests(
                adlc_evidence::GitHub::new(
                    server.url.clone(),
                    "example/project".into(),
                    adlc_evidence::Secret::new(["synthetic", "write"].join("-")),
                )
                .unwrap(),
            );
            let mut asked = Vec::new();
            let mut ask = |question: &str| {
                asked.push(question.to_owned());
                answer
            };
            let got = link_report(
                &repo,
                &dir,
                "T-1",
                &host,
                7,
                &"a".repeat(40),
                link,
                Consent::Ask(&mut ask),
            );
            assert_eq!(got, (status, None), "{answer}");
            assert_eq!(asked, [description_question(7)], "one question");
            let patches = server
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.starts_with("PATCH "))
                .count();
            assert_eq!(patches, writes, "{answer}");
        }
    }

    #[test]
    fn the_filter_check_names_what_github_refuses() {
        // 140 characters: GitHub takes it when a space follows.
        let long = format!("https://example.com/{}", "a".repeat(120));
        for (html, refused) in [
            (format!("<a href=\"{long}\">label</a>"), Some("no space")),
            (format!("<a href=\"{long}\" >label</a>"), None),
            (
                "<p>See [the spec](docs/spec.md).</p>".into(),
                Some("\"](\""),
            ),
            ("<p>![logo]</p>".into(), Some("\"![\"")),
            ("<p>[1]: https://example.com</p>".into(), Some("\"]:\"")),
            (
                "<p>&#91;the spec&#93;(docs/spec.md) &#91;1&#93;: x</p>".into(),
                None,
            ),
            ("<img alt=\"a\"\nsrc=\"data:,\">".into(), Some("<img>")),
            ("<img src=\"data:,?a&b\">".into(), Some("<img>")),
            ("<img alt=\"a\" src=\"data:,\"><p>a & b</p>".into(), None),
            (
                "<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>".into(),
                None,
            ),
        ] {
            let problem = host_filter_problem(&html);
            match refused {
                Some(cause) => assert!(
                    problem.as_deref().is_some_and(|p| p.contains(cause)),
                    "{html}: {problem:?}"
                ),
                None => assert_eq!(problem, None, "{html}"),
            }
        }
        // A page that the filter would refuse is kept, and nothing goes to GitHub.
        let dir = crate::testutil::temp_dir("filter-refusal");
        let server = crate::pull_request_step::host_fixture::Server::new();
        let host = super::super::GitHubPullRequests(
            adlc_evidence::GitHub::new(
                server.url.clone(),
                "example/project".into(),
                adlc_evidence::Secret::new(["synthetic", "read"].join("-")),
            )
            .unwrap(),
        );
        let record = publish(
            &dir,
            &host,
            (7, "https://github.com/example/project/pull/7"),
            "adlc-run-report",
            "<p>See [the spec](docs/spec.md).</p>",
            None,
        );
        assert_eq!(record["status"], "saved", "{record}");
        assert!(
            record["reason"]
                .as_str()
                .unwrap()
                .contains("content filter"),
            "{record}"
        );
        assert!(server.requests.lock().unwrap().is_empty());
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
