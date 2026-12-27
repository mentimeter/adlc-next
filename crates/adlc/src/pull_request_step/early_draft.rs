//! The draft pull request that ADLC opens before review (contract §6, "`pull-request`: the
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

/// The sentence of the banner at the top of the early draft description. The check of the
/// `pull-request` step refuses a description that still holds it.
pub(crate) const BANNER_TEXT: &str = "This pull request is a draft. Review is still running, and the run replaces this description when it ends.";

/// The headings of the description when the run base has no single template, as the body
/// guide names them.
const PARTS: &[&str] = &[
    "Why",
    "What it solves",
    "What changes",
    "Evidence",
    "Unknowns",
];

/// The text under a heading that the run writes only when review ends.
const LATER: &str = "The run writes this part when review ends.";

/// The text under a findings heading before review ends.
const FINDINGS: &str = "Review is still running. No findings are in yet.";

/// The steps before which ADLC opens the early draft: the first review step of the run.
const BEFORE: &[&str] = &["review", "second-opinion"];

/// What ADLC did about the early draft of one run.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub schema: String,
    /// The commit that ADLC pushed for the draft.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The pull request that the draft is, when ADLC opened or found one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull: Option<PlanPull>,
    /// Whether ADLC found an open pull request of the branch instead of opening one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reused: bool,
    /// Why ADLC opened no draft, when it did not try the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// Whether the skip needs no caveat: a run without a plan step had no usable title.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// Why opening the draft failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The early draft record of the run in `dir`.
pub(crate) fn stored(dir: &Path) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
}

/// The pull request that ADLC opened, or found, before review.
pub(crate) fn pull(dir: &Path) -> Option<PlanPull> {
    stored(dir).and_then(|record| record.pull)
}

/// The caveat for the description when ADLC could not open the early draft.
pub(crate) fn caveat(dir: &Path) -> Option<String> {
    let record = stored(dir)?;
    let why = record.error.or(record.skipped.filter(|_| !record.quiet))?;
    Some(format!(
        "ADLC could not open the draft pull request before review, so CI and reviewers saw the change only at the end: {why}"
    ))
}

/// Whether ADLC wants an early draft at `step`, the step that is open after a `done`.
/// `off` is true when the repository set `pullRequest.earlyDraft` to `false`.
pub(crate) fn wanted_at(step: &str, eval: bool, hold: bool, off: bool) -> bool {
    !eval && !hold && !off && BEFORE.contains(&step)
}

/// Whether the repository turned the early draft off with `pullRequest.earlyDraft` in the
/// config of the run base. A config that cannot be read turns it off: ADLC never opens a
/// pull request against a setting that it cannot read.
fn turned_off(top: &Path, dir: &Path) -> bool {
    let state: Value = std::fs::read(dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    match super::run_base_config(top, dir, &state) {
        Ok(None) => false,
        Ok(Some(config)) => {
            adlc_paths::config::pull_request_early_draft(&config).map_or(true, |on| !on)
        }
        Err(_) => true,
    }
}

/// The interim title: the plan title, when it matches the repository's title pattern and holds
/// no CI-skip marker. `Err` holds why ADLC cannot use it.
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

/// The early draft description, in the shape of the final one (contract §6, "`pull-request`:
/// the early draft"): the banner, then each heading of the template, or of the body guide when
/// the run base has no single template. The spec at `commit` fills the parts it can.
fn interim_body(top: &Path, dir: &Path, run: &str, commit: &str) -> String {
    let spec_path = super::guide::spec_path(&crate::state::folder_in_dir(dir, run));
    let spec_text = super::commit_has(top, commit, &spec_path)
        .then(|| {
            let mut command = adlc_evidence::git_read_command(top).ok()?;
            command.args(["cat-file", "blob", &format!("{commit}:{spec_path}")]);
            let output = adlc_evidence::git_output(&mut command, &[]).ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8(output.stdout).ok())
                .flatten()
        })
        .flatten();
    let url = spec_text
        .is_some()
        .then(|| super::blob_url(top, commit, &spec_path))
        .flatten();
    let template = adlc_packs::changes::base(dir)
        .ok()
        .and_then(|base| adlc_packs::team_rules::pull_request_template(top, &base).ok())
        .and_then(|template| template.file)
        .map(|(_, text)| super::body::template_headings(&text));
    draft_body(template.as_deref(), spec_text.as_deref(), url.as_deref())
}

/// What one heading of the early draft holds, from the words of its key.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Intent,
    Outcomes,
    Design,
    Files,
    Checks,
    Unknowns,
    Findings,
    Later,
}

/// The role of a heading key. The first row with a word of the key wins.
fn role(key: &str) -> Role {
    const ROWS: &[(&[&str], Role)] = &[
        (&["finding", "findings", "review"], Role::Findings),
        (
            &["unknowns", "unknown", "risks", "risk", "caveats", "gaps"],
            Role::Unknowns,
        ),
        (
            &[
                "testing",
                "tests",
                "test",
                "evidence",
                "verification",
                "checks",
            ],
            Role::Checks,
        ),
        (&["solves", "done", "outcomes", "goals"], Role::Outcomes),
        (
            &["implementation", "approach", "design", "changes"],
            Role::Design,
        ),
        (&["files", "in it", "contents"], Role::Files),
        (
            &[
                "why",
                "summary",
                "overview",
                "description",
                "context",
                "motivation",
            ],
            Role::Intent,
        ),
    ];
    let padded = format!(" {key} ");
    ROWS.iter()
        .find(|(words, _)| {
            words
                .iter()
                .any(|word| padded.contains(&format!(" {word} ")))
        })
        .map_or(Role::Later, |(_, role)| *role)
}

/// The early draft description from the template's headings, the spec text and the spec's
/// URL. No model writes it. Each section holds what the spec already says, so a run that stops
/// in review still leaves a description that stands on its own.
pub(crate) fn draft_body(
    template: Option<&[String]>,
    spec: Option<&str>,
    spec_url: Option<&str>,
) -> String {
    use adlc_ticket::spec::Section;
    let spec = spec.and_then(|text| adlc_ticket::spec::parse(text).ok());
    let section = |part: Section| {
        spec.as_ref()
            .and_then(|spec| spec.section(part))
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let headings: Vec<String> = match template {
        Some(headings) if !headings.is_empty() => headings.to_vec(),
        _ => PARTS.iter().map(|part| (*part).to_owned()).collect(),
    };
    let roles: Vec<Role> = headings
        .iter()
        .map(|heading| role(&super::body::heading_key(heading)))
        .collect();
    let files = || {
        let files: Vec<String> = spec
            .as_ref()
            .map(|spec| spec.changed_files())
            .unwrap_or_default()
            .into_iter()
            .map(|(_, path)| format!("- `{path}`"))
            .collect();
        (!files.is_empty()).then(|| format!("Files the plan changes:\n\n{}", files.join("\n")))
    };
    let join = |parts: Vec<Option<String>>| {
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    };
    let fill = |role: Role| -> Option<String> {
        match role {
            Role::Intent => section(Section::Intent),
            Role::Outcomes => section(Section::DoneWhen),
            // Without a heading of its own, the file list goes under the design.
            Role::Design if !roles.contains(&Role::Files) => {
                join(vec![section(Section::BehaviorChoices), files()])
            }
            Role::Design => section(Section::BehaviorChoices),
            Role::Files => join(vec![
                files(),
                section(Section::BehaviorChoices).filter(|_| !roles.contains(&Role::Design)),
            ]),
            Role::Checks => {
                let checks: Vec<String> = spec
                    .as_ref()
                    .map(|spec| spec.checks())
                    .unwrap_or_default()
                    .into_iter()
                    .map(|check| format!("{}. `{}`", check.number, check.command))
                    .collect();
                join(vec![
                    (!checks.is_empty()).then(|| {
                        format!(
                            "The checks that prove the outcomes:\n\n{}",
                            checks.join("\n")
                        )
                    }),
                    section(Section::ChangedTests).map(|text| format!("Changed tests:\n\n{text}")),
                    section(Section::QualityRepairs)
                        .filter(|text| text != "None.")
                        .map(|text| format!("Quality repairs:\n\n{text}")),
                ])
            }
            Role::Unknowns => join(vec![
                section(Section::KnownGaps).map(|text| format!("Known gaps:\n\n{text}")),
                section(Section::OutOfScope).map(|text| format!("Out of scope:\n\n{text}")),
            ])
            .or_else(|| {
                spec.is_some()
                    .then(|| "The spec records no known gaps.".to_owned())
            }),
            Role::Findings => Some(FINDINGS.to_owned()),
            Role::Later => None,
        }
    };
    let mut body = format!("> [!WARNING]\n> {BANNER_TEXT}\n");
    for (index, heading) in headings.iter().enumerate() {
        let mut part = fill(roles[index]);
        // The first part leads with the intent when no heading of its own takes it, and
        // links the spec as the guide asks.
        if index == 0 {
            if roles[0] != Role::Intent && !roles.contains(&Role::Intent) {
                part = join(vec![section(Section::Intent), part]);
            }
            let text = part.unwrap_or_else(|| LATER.to_owned());
            part = Some(match spec_url {
                Some(url) => format!("{text}\n\n- See [spec]({url})."),
                None => text,
            });
        }
        let text = part.unwrap_or_else(|| LATER.to_owned());
        body.push_str(&format!("\n## {heading}\n\n{text}\n"));
    }
    body
}

/// Why ADLC opened no early draft, before it tried the host.
#[derive(Debug)]
pub(crate) struct Skipped {
    pub why: String,
    /// Whether the pull request description must state the skip as a caveat.
    pub caveat: bool,
}

/// The longest request line that the early draft uses as its title.
const REQUEST_TITLE_LIMIT: usize = 100;

/// The title of the early draft. A run with a plan step uses the pull request title that the plan
/// wrote, then the plan title. A run without one uses the first valid title of: those two, the
/// title of the linked issue or ticket, and the first line of the request. When none is valid, it
/// skips the draft with no caveat.
pub(crate) fn pick_title(
    planned: bool,
    pull_request_title: Option<&str>,
    plan: Option<&str>,
    issue: Option<&str>,
    request: &str,
    pattern: Option<&str>,
    skip_tokens: &[String],
) -> Result<String, Skipped> {
    let from_plan = interim_title(pull_request_title, pattern, skip_tokens)
        .or_else(|_| interim_title(plan, pattern, skip_tokens));
    if planned {
        return from_plan.map_err(|why| Skipped { why, caveat: true });
    }
    let line = request
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .filter(|line| line.chars().count() <= REQUEST_TITLE_LIMIT)
        .filter(|_| !crate::named_issue::alone(request));
    from_plan
        .or_else(|_| interim_title(issue, pattern, skip_tokens))
        .or_else(|_| interim_title(line, pattern, skip_tokens))
        .map_err(|_| Skipped {
            why: "the run has no plan step, and neither the linked issue nor the request gives a valid title.".into(),
            caveat: false,
        })
}

/// The title of the early draft, from the plan, the linked issue, the request and the config of
/// the run base.
fn title(top: &Path, dir: &Path, st: &RunState) -> Result<String, Skipped> {
    let refused = |why: String| Skipped { why, caveat: true };
    let state: Value = std::fs::read(dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    let config = super::run_base_config(top, dir, &state).map_err(|r| refused(r.message))?;
    let pattern = super::guide::title_pattern(config.as_ref()).map_err(|r| refused(r.message))?;
    let tokens = match &config {
        Some(config) => super::repository_skip_tokens(config).map_err(|r| refused(r.message))?,
        None => Vec::new(),
    };
    // A run whose step list cannot be read counts as planned: its skip keeps the caveat.
    let planned =
        crate::state::step_ids(dir).is_none_or(|steps| steps.iter().any(|step| step == "plan"));
    let issue = std::fs::read_to_string(dir.join("issue.md"))
        .ok()
        .and_then(|markdown| crate::named_issue::title(&markdown));
    pick_title(
        planned,
        crate::planning::pull_request_title(top, &st.run).as_deref(),
        crate::planning::plan_title(top, &st.run).as_deref(),
        issue.as_deref(),
        &st.request,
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
    title: Result<String, Skipped>,
    host: &GitHubPullRequests,
) -> Record {
    let mut record = Record {
        schema: SCHEMA.into(),
        ..Record::default()
    };
    let title = match title {
        Ok(title) => title,
        Err(skipped) => {
            record.skipped = Some(skipped.why);
            record.quiet = !skipped.caveat;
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
    let mut event = json!({"ts": crate::engine::now_millis(), "event": "early-draft"});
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
pub(crate) fn after_done(
    repo: &Repo,
    st: &mut RunState,
    step: &str,
    hold: bool,
    reply: &mut Value,
) {
    after_done_with(
        repo,
        st,
        step,
        hold,
        reply,
        |dir| turned_off(&repo.top, dir),
        |dir, state| {
            (
                title(&repo.top, dir, state),
                GitHubPullRequests::for_early_draft(&repo.top),
            )
        },
    );
}

type Inputs = (Result<String, Skipped>, Result<GitHubPullRequests, Refusal>);

fn after_done_with(
    repo: &Repo,
    st: &mut RunState,
    step: &str,
    hold: bool,
    reply: &mut Value,
    off: impl FnOnce(&Path) -> bool,
    inputs: impl FnOnce(&Path, &RunState) -> Inputs,
) {
    if !wanted_at(step, st.eval, hold, false) || st.branch.is_none() {
        return;
    }
    let dir = crate::state::run_dir(&repo.common_dir, &st.run);
    // One try per run. A pull request that team review or the owner read found is the draft.
    if stored(&dir).is_some() || super::artifacts::open_pull(&dir).is_some() {
        return;
    }
    // The repository's choice leaves no record: the pull request is not a failed draft.
    if off(&dir) {
        return;
    }
    if !crate::publication::has_origin(repo).unwrap_or(false) {
        return;
    }
    let Ok(head) = crate::git::git(&repo.top, &["rev-parse", "--verify", "HEAD"]) else {
        return;
    };
    let record = match inputs(&dir, st) {
        (title, Ok(host)) => open_with(repo, st, &dir, head.trim(), title, &host),
        (_, Err(refusal)) => Record {
            schema: SCHEMA.into(),
            error: Some(refusal.message),
            ..Record::default()
        },
    };
    save(&dir, &record);
    if let Some(pull) = &record.pull {
        st.pull_request = Some(crate::state::PullRequestRef {
            url: pull.url.clone(),
            number: pull.number,
        });
    }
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
        let rows: &[(&str, &str, bool, bool, bool, bool)] = &[
            ("review", "review", false, false, false, true),
            (
                "second opinion without review",
                "second-opinion",
                false,
                false,
                false,
                true,
            ),
            ("mutation", "mutation", false, false, false, false),
            ("pull-request", "pull-request", false, false, false, false),
            ("eval run", "review", true, false, false, false),
            ("held pull request", "review", false, true, false, false),
            (
                "repository turned it off",
                "review",
                false,
                false,
                true,
                false,
            ),
        ];
        for (name, step, eval, hold, off, want) in rows {
            assert_eq!(wanted_at(step, *eval, *hold, *off), *want, "{name}");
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
        let folder = dir.join(".adlc/changes/T-1");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("spec.md"),
            "# Keep drafts\n\n## Intent\n\nOffline saves keep the draft.\n\n## Done when\n\n1. A lost network keeps the text.\n\n## Out of scope\n\n---\n\n## Appendix\n\n### Checks\n\nCheck 1: `true`\n",
        )
        .unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "--quiet", "-m", "feat: work"]);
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
        let (_scratch, repo, mut st) = run_repo("early-draft-open");
        let server = super::super::host_fixture::Server::new();
        let pulls = "/repos/example/project/pulls";
        server.respond_path(&format!("POST {pulls}"), 201, pull(9));
        let call = |st: &mut RunState, step: &str, hold: bool| {
            let mut reply = json!({"ok": true});
            after_done_with(
                &repo,
                st,
                step,
                hold,
                &mut reply,
                |_| false,
                |_, _| (Ok("feat(core): early".into()), Ok(host(&server))),
            );
            reply
        };
        // No draft while mutation is open, or while the owner holds the pull request.
        assert!(call(&mut st, "mutation", false).get("earlyDraft").is_none());
        assert!(call(&mut st, "review", true).get("earlyDraft").is_none());
        assert!(st.pull_request.is_none());
        // A repository that turned the draft off gets none, and the run keeps no record of it.
        let mut off = json!({"ok": true});
        after_done_with(
            &repo,
            &mut st,
            "review",
            false,
            &mut off,
            |_| true,
            |_, _| (Ok("feat(core): early".into()), Ok(host(&server))),
        );
        assert!(off.get("earlyDraft").is_none(), "{off}");
        assert!(server.requests.lock().unwrap().is_empty());
        let folder = crate::state::run_dir(&repo.common_dir, &st.run);
        assert!(stored(&folder).is_none());
        let reply = call(&mut st, "review", false);
        assert_eq!(reply["earlyDraft"]["ok"], true, "{reply}");
        assert_eq!(reply["earlyDraft"]["number"], 9, "{reply}");
        let dir = crate::state::run_dir(&repo.common_dir, &st.run);
        assert_eq!(super::super::opened_draft(&dir).map(|p| p.number), Some(9));
        assert_eq!(
            st.pull_request
                .as_ref()
                .map(|pr| (pr.number, pr.url.as_str())),
            Some((9, "https://github.com/example/project/pull/9"))
        );
        let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
        let opened = log
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|line| line["event"] == "early-draft")
            .expect("early-draft log event");
        assert!(opened["ts"].as_u64().is_some(), "{opened}");
        assert_eq!(
            super::super::artifacts::open_pull(&dir).map(|p| p.0),
            Some(9)
        );
        // ADLC pushed the run branch at HEAD and opened a draft against main.
        let head = git(&repo.top, &["rev-parse", "HEAD"]);
        let origin = repo.top.join(".git/origin.git");
        assert_eq!(git(&origin, &["rev-parse", "refs/heads/change"]), head);
        let bodies = server.bodies.lock().unwrap().clone();
        let created = bodies.iter().find(|b| b["head"] == "change").unwrap();
        assert_eq!(created["draft"], true, "{created}");
        assert_eq!(created["base"], "main", "{created}");
        assert_eq!(created["title"], "feat(core): early", "{created}");
        // The description has the final shape under the banner, and the final check refuses it.
        let body = created["body"].as_str().unwrap();
        assert!(
            body.starts_with(&format!("> [!WARNING]\n> {BANNER_TEXT}\n")),
            "{body}"
        );
        let headings: Vec<&str> = body
            .lines()
            .filter_map(|line| line.strip_prefix("## "))
            .collect();
        assert_eq!(headings, PARTS, "{body}");
        assert!(body.contains("Offline saves keep the draft."), "{body}");
        assert!(body.contains("1. A lost network keeps the text."), "{body}");
        let report = super::super::body::check(body, &super::super::body::Rules::default());
        assert!(
            report.refusals.iter().any(|p| p.rule == "draft-banner"),
            "{report:?}"
        );
        // One try per run: a later review step opens nothing new.
        let before = server.requests.lock().unwrap().len();
        assert!(
            call(&mut st, "second-opinion", false)
                .get("earlyDraft")
                .is_none()
        );
        assert_eq!(server.requests.lock().unwrap().len(), before);
    }

    #[test]
    fn a_title_or_host_failure_opens_no_draft_and_never_blocks() {
        // (name, title, host, caveat)
        let rows: &[(&str, Option<bool>, bool, bool)] = &[
            ("title breaks the pattern", Some(true), true, true),
            ("quick run with no usable title", Some(false), true, false),
            ("no token", None, false, true),
        ];
        for (name, skip, host_ok, want_caveat) in rows {
            let (_scratch, repo, mut st) = run_repo("early-draft-skip");
            let server = super::super::host_fixture::Server::new();
            let mut reply = json!({"ok": true});
            after_done_with(
                &repo,
                &mut st,
                "review",
                false,
                &mut reply,
                |_| false,
                |_, _| {
                    (
                        match skip {
                            None => Ok("feat: x".into()),
                            Some(caveat) => Err(Skipped {
                                why: "no match.".into(),
                                caveat: *caveat,
                            }),
                        },
                        if *host_ok {
                            Ok(host(&server))
                        } else {
                            Err(Refusal::new("plan-review-host", "No token.", "Log in."))
                        },
                    )
                },
            );
            assert_eq!(reply["ok"], true, "{name}: {reply}");
            assert_eq!(reply["earlyDraft"]["ok"], false, "{name}: {reply}");
            assert!(server.requests.lock().unwrap().is_empty(), "{name}");
            let dir = crate::state::run_dir(&repo.common_dir, &st.run);
            assert!(super::super::opened_draft(&dir).is_none(), "{name}");
            assert!(st.pull_request.is_none(), "{name}");
            assert_eq!(caveat(&dir).is_some(), *want_caveat, "{name}");
        }
    }

    #[test]
    fn a_run_without_a_plan_step_takes_its_title_from_the_issue_then_the_request() {
        let tokens = Vec::new();
        let long = "word ".repeat(30);
        /// (name, planned, plan, issue, request, pattern, title, caveat when skipped)
        type Row<'a> = (
            &'a str,
            bool,
            Option<&'a str>,
            Option<&'a str>,
            &'a str,
            Option<&'a str>,
            Option<&'a str>,
            bool,
        );
        let rows: &[Row] = &[
            (
                "planned run uses the plan title",
                true,
                Some("feat: plan"),
                Some("Issue"),
                "Request",
                None,
                Some("feat: plan"),
                true,
            ),
            (
                "planned run without a plan title keeps the caveat",
                true,
                None,
                Some("Issue title"),
                "Request",
                None,
                None,
                true,
            ),
            (
                "quick run uses the issue title",
                false,
                None,
                Some("Fix the save button"),
                "Fix #7",
                None,
                Some("Fix the save button"),
                false,
            ),
            (
                "quick run uses the request line",
                false,
                None,
                None,
                "\n  Fix the save button\nMore text",
                None,
                Some("Fix the save button"),
                false,
            ),
            (
                "issue title breaks the pattern, request matches",
                false,
                None,
                Some("Save button"),
                "fix(app): keep the draft",
                Some("^fix"),
                Some("fix(app): keep the draft"),
                false,
            ),
            (
                "request that is only a reference",
                false,
                None,
                None,
                "#7",
                None,
                None,
                false,
            ),
            (
                "request line too long",
                false,
                None,
                None,
                &long,
                None,
                None,
                false,
            ),
            (
                "nothing matches the pattern",
                false,
                None,
                Some("Save"),
                "Keep it",
                Some("^fix"),
                None,
                false,
            ),
        ];
        for (name, planned, plan, issue, request, pattern, want, caveat) in rows {
            let got = pick_title(*planned, None, *plan, *issue, request, *pattern, &tokens);
            match (got, want) {
                (Ok(title), Some(want)) => assert_eq!(title, *want, "{name}"),
                (Err(skipped), None) => assert_eq!(skipped.caveat, *caveat, "{name}"),
                (got, _) => panic!("{name}: {got:?}"),
            }
        }
        /// (name, planned, pull request title, plan title, pattern, title)
        type Written<'a> = (
            &'a str,
            bool,
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
            Option<&'a str>,
        );
        let written: &[Written] = &[
            (
                "planned run prefers the pull request title",
                true,
                Some("feat(app): save"),
                Some("Save"),
                None,
                Some("feat(app): save"),
            ),
            (
                "quick run prefers the pull request title",
                false,
                Some("feat(app): save"),
                Some("Save"),
                None,
                Some("feat(app): save"),
            ),
            (
                "a blank pull request title falls back to the plan title",
                true,
                Some("  "),
                Some("Save"),
                None,
                Some("Save"),
            ),
            (
                "a pull request title that breaks the pattern falls back to the plan title",
                true,
                Some("Save it"),
                Some("feat: save"),
                Some("^feat"),
                Some("feat: save"),
            ),
            (
                "neither title meets the pattern",
                true,
                Some("Save it"),
                Some("Save"),
                Some("^feat"),
                None,
            ),
        ];
        for (name, planned, pull_request, plan, pattern, want) in written {
            let got = pick_title(
                *planned,
                *pull_request,
                *plan,
                None,
                "Request",
                *pattern,
                &tokens,
            );
            match (got, want) {
                (Ok(title), Some(want)) => assert_eq!(title, *want, "{name}"),
                (Err(skipped), None) => assert!(skipped.caveat, "{name}"),
                (got, _) => panic!("{name}: {got:?}"),
            }
        }
    }

    #[test]
    fn the_early_draft_takes_the_pull_request_title_of_the_plan_then_the_plan_title() {
        // (name, pull request title in the ticket, title pattern, title)
        let rows: &[(&str, Option<&str>, Option<&str>, &str)] = &[
            (
                "the plan wrote one",
                Some("feat(export): export rows"),
                None,
                "feat(export): export rows",
            ),
            ("an older ticket has none", None, None, "Export rows"),
            (
                "it breaks the pattern",
                Some("feat(export): export rows"),
                Some("^[A-Z]"),
                "Export rows",
            ),
            (
                "it meets the pattern",
                Some("feat(export): export rows"),
                Some("^feat"),
                "feat(export): export rows",
            ),
        ];
        for (name, written, pattern, want) in rows {
            let (_scratch, repo, mut st) = run_repo("early-draft-title");
            let run = "T-01MAHDK0SF5FAAEEFQQJJMKYV5";
            st.run = run.into();
            std::fs::create_dir_all(crate::state::run_dir(&repo.common_dir, run)).unwrap();
            let mut ticket: Value = serde_json::from_str(include_str!(
                "../../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
            ))
            .unwrap();
            ticket["id"] = json!(run);
            ticket["decisions"] = json!([]);
            if let Some(written) = written {
                ticket["pullRequestTitle"] = json!(written);
            }
            // adlc-lint-ignore run-data-reference -- the test builds a fake run folder
            let folder = repo.top.join(".adlc/changes").join(run);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::copy(
                // adlc-lint-ignore run-data-reference -- the fake run folder of run_repo
                repo.top.join(".adlc/changes/T-1/spec.md"),
                folder.join("spec.md"),
            )
            .unwrap();
            std::fs::write(folder.join("ticket.json"), ticket.to_string()).unwrap();
            if let Some(pattern) = pattern {
                std::fs::write(
                    repo.top.join(".adlc/config.json"),
                    json!({"pullRequest": {"titlePattern": pattern}}).to_string(),
                )
                .unwrap();
                git(&repo.top, &["add", ".adlc/config.json"]);
                git(&repo.top, &["commit", "--quiet", "-m", "chore: config"]);
                let base = git(&repo.top, &["rev-parse", "HEAD"]);
                std::fs::write(
                    crate::state::run_dir(&repo.common_dir, run).join("state.json"),
                    json!({"signal_base": {"base": base, "start_head": base}}).to_string(),
                )
                .unwrap();
            }
            let dir = crate::state::run_dir(&repo.common_dir, run);
            let got = title(&repo.top, &dir, &st).unwrap_or_else(|s| panic!("{name}: {}", s.why));
            assert_eq!(got, *want, "{name}");
        }
    }

    #[test]
    fn every_section_of_the_early_draft_holds_what_the_spec_says() {
        let spec = "# Keep drafts\n\n## Intent\n\nOffline saves keep the draft.\n\n## Done when\n\n1. A lost network keeps the text.\n\n## Behavior choices\n\n- The draft lives in local storage.\n\n## Out of scope\n\n- Sync across devices.\n\n## Known gaps\n\n- Old browsers lose the draft.\n\n## Quality repairs\n\n- Add the missing test.\n\n---\n\n## Appendix\n\n### Changes\n\n- `src/draft.rs`: keep the text.\n\n### Checks\n\nCheck 1: `cargo test draft`\n";
        let template: Vec<String> = [
            "🧩 Summary",
            "✅ What it solves",
            "📚 What's in it",
            "🛠️ Implementation",
            "🤖 Findings",
            "🧪 Testing",
            "❓ Unknowns",
        ]
        .map(String::from)
        .to_vec();
        // Each row: a heading, and text that its section holds.
        let rows: &[(&str, &str)] = &[
            ("🧩 Summary", "Offline saves keep the draft."),
            ("🧩 Summary", "- See [spec](https://example.test/spec)."),
            ("✅ What it solves", "1. A lost network keeps the text."),
            ("📚 What's in it", "- `src/draft.rs`"),
            ("🛠️ Implementation", "- The draft lives in local storage."),
            ("🤖 Findings", FINDINGS),
            ("🧪 Testing", "1. `cargo test draft`"),
            ("🧪 Testing", "Add the missing test."),
            ("❓ Unknowns", "- Old browsers lose the draft."),
            ("❓ Unknowns", "- Sync across devices."),
            ("Why", "Offline saves keep the draft."),
            ("What changes", "- `src/draft.rs`"),
            ("What changes", "- The draft lives in local storage."),
            ("Evidence", "1. `cargo test draft`"),
            ("Unknowns", "- Old browsers lose the draft."),
        ];
        let templated = draft_body(
            Some(&template),
            Some(spec),
            Some("https://example.test/spec"),
        );
        let default = draft_body(None, Some(spec), Some("https://example.test/spec"));
        for body in [&templated, &default] {
            assert!(!body.contains(LATER), "{body}");
        }
        let part = |body: &str, heading: &str| -> String {
            let start = body
                .find(&format!("## {heading}\n"))
                .unwrap_or_else(|| panic!("{heading}: {body}"));
            let rest = &body[start + 3..];
            rest[..rest.find("\n## ").unwrap_or(rest.len())].to_owned()
        };
        for (heading, text) in rows {
            let body = if template.iter().any(|h| h == heading) {
                &templated
            } else {
                &default
            };
            assert!(part(body, heading).contains(text), "{heading}: {body}");
        }
        let none = draft_body(
            None,
            Some(&spec.replace("- Add the missing test.", "None.")),
            Some("https://example.test/spec"),
        );
        assert!(!none.contains("Quality repairs"), "{none}");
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
