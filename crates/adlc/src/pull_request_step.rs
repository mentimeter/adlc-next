//! The read-only check after certification. Only the owner can merge.
use crate::{
    build_steps::HeldCheck,
    refusal::Refusal,
    settings::{DescriptionChoice, Settings},
    state::{self, Question},
    steps::{CheckCtx, Outcome, Step},
};
use adlc_evidence::GitHub;
#[cfg(test)]
use adlc_evidence::Secret;
use adlc_evidence::resolution::{self, Resolution, Tier};
use adlc_paths::config::normalize_skip_text;
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
pub mod artifacts;
pub(crate) mod body;
pub(crate) mod early_draft;
pub(crate) mod evidence_table;
mod feedback_host;
pub(crate) mod follow_ups;
pub(crate) mod footer_summary;
pub(crate) mod guide;
pub(crate) mod issue_comment;
pub(crate) mod measure_report;
mod planning_host;
pub mod release;
pub(crate) mod report_markdown;
pub(crate) mod run_report;
pub(crate) mod screenshots;
mod team_host;
pub(crate) mod test_proof;
pub(crate) mod tour;
pub(crate) mod version_line;
pub(crate) mod visual_report;
pub(crate) use team_host::{PlanPull, team_host_error};

/// The line that each planner and builder brief, and the build and `minimal` instructions,
/// carry. The owner's title rule never reaches commit subjects.
pub const COMMIT_SUBJECT_LINE: &str = "Write each commit subject as `type(scope): summary`.";

/// The lines that end the `pull-request` instruction: the guide file, the body file, the
/// repository's title rule and the owner's title rule. ADLC writes the guide first. These
/// lines are never cut.
pub(crate) fn tail(
    top: &Path,
    dir: &Path,
    run: &str,
    settings: &Settings,
    without_you: Option<&str>,
) -> Result<String, Refusal> {
    let facts = guide::Facts::read(top, dir, run);
    let caveats = guide::caveats(top, dir, run, without_you);
    let path = guide::write(
        dir,
        &facts,
        &caveats,
        &settings.pull_request_description_rule,
    )
    .map_err(|error| {
        Refusal::new(
            "state-io",
            format!("Cannot write the pull request guide in the run folder: {error}."),
            "Make the run folder writable, then call next again.",
        )
    })?;
    let mut text = format!(
        "\nPull request guide (run folder): `{}`. Body file: `{}`.",
        crate::path_text::run_path(&path).display(),
        crate::path_text::run_path(&dir.join(guide::BODY_FILE)).display()
    );
    if let Some(tour) = tour::sentence(top, dir, run, false) {
        text.push_str(&tour);
    }
    if let Some(rule) = &facts.title_rule {
        text.push_str(&format!("\nRepository title rule: {rule}"));
    }
    if let Some(sentence) = crate::settings::title_rule_sentence(&settings.pull_request_title_rule)
    {
        text.push_str(&format!("\n{sentence}"));
    }
    Ok(text)
}

/// The most words of title rule text that a planner brief carries, so the brief stays
/// within its word limit. A longer rule keeps its first words and ends with an ellipsis.
const PLANNER_TITLE_RULE_WORDS: usize = 50;

fn shorten_rule(rule: &str, budget: usize) -> String {
    let words: Vec<&str> = rule.split_whitespace().collect();
    if words.len() <= budget {
        return rule.trim().to_owned();
    }
    format!("{}…", words[..budget].join(" "))
}

/// The pull request title rules for a planner brief: the repository's rule and the owner's
/// personal rule, for `pullRequestTitle` only. Empty when neither rule is set. The repository
/// rule wins over the owner's personal rule.
pub(crate) fn planner_title_rules(
    top: &Path,
    dir: &Path,
    settings: &Settings,
) -> Result<String, Refusal> {
    let config = guide::base_config(top, dir)?;
    let repository = guide::title_rule(config.as_ref())?;
    let personal = settings.pull_request_title_rule.trim();
    let personal_applies = crate::settings::title_rule_sentence(personal).is_some();
    if repository.is_none() && !personal_applies {
        return Ok(String::new());
    }
    let budget = if repository.is_some() && personal_applies {
        PLANNER_TITLE_RULE_WORDS / 2
    } else {
        PLANNER_TITLE_RULE_WORDS
    };
    let mut text = String::from("Title rules: `pullRequestTitle` only; the repository rule wins.");
    if let Some(rule) = repository {
        text.push_str(&format!(
            "\nRepository title rule: {}",
            shorten_rule(&rule, budget)
        ));
    }
    if personal_applies {
        let rule = shorten_rule(personal, budget);
        if let Some(sentence) = crate::settings::title_rule_sentence(&rule) {
            text.push_str(&format!("\n{sentence}"));
        }
    }
    Ok(text)
}

/// The id of the owner question whether to keep the description of the branch's pull request.
/// ADLC no longer asks it. A run that asked it earlier still records its answer.
pub const DESCRIPTION_QUESTION: &str = "pr-description";

/// The instruction when the run keeps the description of the branch's pull request.
const KEPT_DESCRIPTION: &str = "The run keeps the pull request description as its authors wrote it. Do not edit their text. Call done without `text`: ADLC writes its footer block after their text into the body file and names the `gh pr edit` command to run. Keep the head at the certified commit and do not merge.";

/// The pull request that the owner read found for a retroactive run, from run state.
fn earlier_pull_request(state: &Value) -> Option<&Value> {
    state["retroactive"]["owner"]
        .get("pullRequest")
        .filter(|pull| pull["number"].is_u64())
}

/// The owner's answer to [`DESCRIPTION_QUESTION`].
fn answered_choice(answers: &[crate::state::Answer]) -> Option<DescriptionChoice> {
    answers
        .iter()
        .rev()
        .find(|answer| answer.question == DESCRIPTION_QUESTION)
        .and_then(|answer| DescriptionChoice::parse(&answer.text))
}

/// Whether the run keeps the description of the branch's earlier pull request (contract §6,
/// "`pull-request`: an earlier description"). The run keeps it and adds only ADLC's footer
/// block, unless the personal `pullRequest.description` is `update`. An `update` answer of a
/// run that asked before ADLC stopped asking also updates it. ADLC never asks. In an
/// eval run, the run updates it.
fn keeps_description(
    state: &Value,
    answers: &[crate::state::Answer],
    setting: Option<DescriptionChoice>,
    eval: bool,
) -> bool {
    !eval
        && earlier_pull_request(state).is_some()
        && setting.or_else(|| answered_choice(answers)) != Some(DescriptionChoice::Update)
}

/// What the description records for each evidence check of the run's spec in the working
/// tree, in outcome order. Empty when the spec cannot be read.
pub(crate) fn evidence_records(top: &Path, folder: &str) -> Vec<String> {
    std::fs::read_to_string(top.join(guide::spec_path(folder)))
        .ok()
        .and_then(|text| adlc_ticket::spec::parse(&text).ok())
        .map(|spec| guide::evidence_records(&spec))
        .unwrap_or_default()
}

/// The `checksAtReopen` field of a feedback round record: each held check, with its line and
/// the key of its current state (contract §6, "Review: design changes").
pub(crate) fn checks_at_reopen(checks: &[HeldCheck]) -> Value {
    Value::Array(
        checks
            .iter()
            .map(|check| json!({"line": check.line, "key": check.key}))
            .collect(),
    )
}

/// The owner kept the open decisions as built: the latest feedback round found the pull
/// request ready, and it knew each design change of `ids` and each check of `checks` with the
/// same key. A round record without these fields holds the pull request a draft.
fn kept_as_built(dir: &std::path::Path, ids: &[String], checks: &[HeldCheck]) -> bool {
    let Some(round) = crate::reopen::latest_round(dir) else {
        return false;
    };
    if round["draftAtReopen"] != false {
        return false;
    }
    let ids_known = ids.is_empty()
        || round["decisionsAtReopen"].as_array().is_some_and(|known| {
            ids.iter()
                .all(|id| known.iter().any(|k| k.as_str() == Some(id)))
        });
    let checks_known = checks.is_empty()
        || round["checksAtReopen"].as_array().is_some_and(|known| {
            checks.iter().all(|check| {
                known.iter().any(|k| {
                    k["line"].as_str() == Some(&check.line) && k["key"].as_str() == Some(&check.key)
                })
            })
        });
    ids_known && checks_known
}

/// Records that a refusal asked the agent to turn this pull request back into a draft, so the
/// final check asks to mark it ready again (contract §6, "Base-sync conflicts").
fn log_draft_undo(dir: &Path, number: u64) -> Result<(), Refusal> {
    state::append_log(
        dir,
        &json!({
            "ts": crate::engine::now_millis(),
            "event": "draft-undo",
            "number": number,
        }),
    )
    .map_err(|_| host_error("Make log.jsonl writable, then call done."))
}

/// Records that the pull request is ready again, so the agent no longer owes the draft.
fn clear_draft_undo(dir: &Path, number: u64) -> Result<(), Refusal> {
    state::append_log(
        dir,
        &json!({
            "ts": crate::engine::now_millis(),
            "event": "draft-undo-done",
            "number": number,
        }),
    )
    .map_err(|_| host_error("Make log.jsonl writable, then call done."))
}

/// Whether a refusal asked the agent to turn this pull request back into a draft and the pull
/// request has not been ready since.
fn draft_undo_logged(dir: &Path, number: u64) -> bool {
    std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["number"].as_u64() == Some(number))
        .fold(false, |active, line| match line["event"].as_str() {
            Some("draft-undo") => true,
            Some("draft-undo-done") => false,
            _ => active,
        })
}

/// The refusal of a pull request whose draft state does not match what the run wants. A ready
/// pull request is refused while the run leaves a decision for the owner: a design change, a
/// changed check, or a failed step whose tests fail the same way on the run base. The owner can
/// keep the first two as built at a feedback round, never the last (contract §6, "Tests that
/// fail the same way on the run base"). A draft is refused when the run opened this pull
/// request as a draft or asked to turn it into a draft, and wants it ready for review.
fn ready_refusal(
    dir: &Path,
    number: u64,
    draft: bool,
    ids: &[String],
    checks: &[HeldCheck],
    on_base: bool,
    setting: bool,
) -> Option<(String, String)> {
    if draft {
        let asked = opened_draft(dir).is_some_and(|opened| opened.number == number)
            || draft_undo_logged(dir, number);
        if asked && expected_draft(dir, checks, on_base, setting) == Some(false) {
            return Some((
                format!("Pull request {number} is still a draft, but nothing holds it as a draft."),
                format!("Run `gh pr ready {number}`, then call done."),
            ));
        }
        return None;
    }
    let what = decisions_text(ids, checks, on_base)?;
    let failed = checks.iter().any(is_compare_failed);
    let message = if failed {
        format!("Pull request {number} is ready for review, but the run leaves {what}.")
    } else {
        format!(
            "Pull request {number} is ready for review, but the run leaves {what} for the owner to decide."
        )
    };
    (on_base || !kept_as_built(dir, ids, checks)).then(|| {
        (
            message,
            format!("Run `gh pr ready {number} --undo` to keep it a draft, then call done."),
        )
    })
}

fn is_compare_failed(check: &HeldCheck) -> bool {
    check.key == crate::build_steps::COMPARE_FAILED_KEY
}

/// The open decisions in words: the design changes by id, then the held checks, then the
/// failed steps whose tests fail the same way on the run base (contract §6, "Tests that fail
/// the same way on the run base"). `None` when the run leaves none.
fn decisions_text(ids: &[String], checks: &[HeldCheck], on_base: bool) -> Option<String> {
    let mut parts = Vec::new();
    if !ids.is_empty() {
        parts.push(format!("design changes ({})", ids.join(", ")));
    }
    let failed = checks.iter().any(is_compare_failed);
    if failed {
        let lines: Vec<&str> = checks
            .iter()
            .filter(|check| is_compare_failed(check))
            .map(|check| check.line.trim())
            .filter(|line| !line.is_empty())
            .collect();
        parts.push(format!(
            "Appendix checks that ADLC could not compare with the approved plan: {}. Next action: call `next` to compare the checks again, or restore the named state",
            lines.join(" ")
        ));
    } else if !checks.is_empty() {
        parts.push("Appendix checks that changed after the plan approval".into());
    }
    if on_base {
        parts.push(
            "a failed step whose tests fail the same way on the run base (the ADLC block names them)"
                .into(),
        );
    }
    (!parts.is_empty()).then(|| parts.join(" and "))
}

/// The draft state that the run expects of its pull request: `Some(true)` a draft, `Some(false)`
/// ready for review, and `None` when the owner kept the open decisions as built and the run
/// leaves the draft state alone. `setting` is the owner's `pullRequest.draft`.
fn expected_draft(dir: &Path, checks: &[HeldCheck], on_base: bool, setting: bool) -> Option<bool> {
    match decision_sentence(dir, checks, on_base) {
        Some((_, true)) => Some(true),
        Some((_, false)) => None,
        None => Some(setting),
    }
}

/// What the instruction says about the draft state while the run leaves design changes or
/// changed checks for the owner (contract §6, "Review: design changes"): `None` when it leaves
/// none. The `bool` is true when the instruction holds the pull request a draft, and false when
/// the owner already kept them as built.
fn decision_sentence(dir: &Path, checks: &[HeldCheck], on_base: bool) -> Option<(String, bool)> {
    let ids = crate::review_findings::decision_ids(dir);
    let failed = checks.iter().any(is_compare_failed);
    let what = decisions_text(&ids, checks, on_base)?;
    // A failed step is never kept as built: the gate stays red until a fix reaches the change.
    Some(if !on_base && kept_as_built(dir, &ids, checks) {
        (
            format!(
                " Do not change the draft state of the pull request: the owner marked it ready to keep the {what} as built."
            ),
            false,
        )
    } else if failed {
        (
            format!(
                " Keep the pull request a draft, whatever the owner's pullRequest.draft setting: the run leaves {what}. Never run `gh pr ready`; the owner marks it ready."
            ),
            true,
        )
    } else {
        (
            format!(
                " Keep the pull request a draft, whatever the owner's pullRequest.draft setting: the run leaves {what} for the owner to decide. Never run `gh pr ready`; the owner marks it ready."
            ),
            true,
        )
    })
}

/// The owner line of the finished message when the run leaves a draft hold: the hold, its
/// reason and the owner's next action. `top` is the run's checkout. `None` when the run leaves
/// no draft hold.
pub(crate) fn draft_hold_line(top: &Path, dir: &Path, run: &str) -> Option<String> {
    let ids = crate::review_findings::decision_ids(dir);
    let checks = crate::build_steps::held_checks_in(top, dir, run);
    let on_base = crate::statements::has_continued_failed_step(top, run);
    let what = decisions_text(&ids, &checks, on_base)?;
    if !on_base && kept_as_built(dir, &ids, &checks) {
        return None;
    }
    let failed = checks.iter().any(is_compare_failed);
    let other = !ids.is_empty() || checks.iter().any(|check| !is_compare_failed(check)) || on_base;
    let next = match (failed, other) {
        (true, true) => {
            "The owner restores the named state or asks the agent to call `next` to compare the checks again, and decides each other item, then marks the pull request ready."
        }
        (true, false) => {
            "The owner restores the named state or asks the agent to call `next` to compare the checks again, then marks the pull request ready."
        }
        (false, _) => "The owner decides each item, then marks the pull request ready.",
    };
    Some(format!(
        " The pull request stays a draft: the run leaves {what}. {next}"
    ))
}

/// The `pull-request` instruction. `evidence` names what the description records for each
/// evidence check of the spec (contract §4, "Evidence checks"). `checks` lists the Appendix
/// checks that hold the pull request a draft (contract §4, "Appendix checks at build").
pub(crate) fn instruction(
    dir: &Path,
    fallback: String,
    draft: bool,
    evidence: &[String],
    checks: &[HeldCheck],
    on_base: bool,
) -> String {
    // A design change or a changed check for the owner keeps the pull request a draft. When the
    // owner kept them as built, the instruction leaves the draft state as it is.
    let draft = expected_draft(dir, checks, on_base, draft);
    let decisions = decision_sentence(dir, checks, on_base).map(|(sentence, _)| sentence);
    if let Some(state) = std::fs::read(dir.join("state.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    {
        let answers: Vec<crate::state::Answer> =
            serde_json::from_value(state["answers"].clone()).unwrap_or_default();
        let eval = state["eval"].as_bool().unwrap_or(false);
        let setting = Settings::load_for_state(eval, dir)
            .ok()
            .and_then(|settings| settings.pull_request_description);
        if keeps_description(&state, &answers, setting, eval) {
            return format!("{KEPT_DESCRIPTION}{}", decisions.unwrap_or_default());
        }
    }
    let mut text = brief(dir, fallback, draft);
    if let Some(sentence) = body::evidence_sentence(evidence) {
        text.push_str(&sentence);
    }
    if let Some(sentence) = follow_ups::instruction(dir, checks) {
        text.push_str(&sentence);
    }
    if let Some(sentence) = decisions {
        text.push_str(&sentence);
    }
    if let Some(explained) = crate::mutation_explanations::sentence(
        dir,
        " In the description, add a section that lists each of these surviving mutants, which the run explained and did not kill with a test:",
    ) {
        text.push_str(&explained);
    }
    if let Some(visual) = crate::visual_step::sentence(dir) {
        text.push_str(&visual);
    }
    text
}

/// The draft pull request that the run opened before `pull-request`: team review's draft, or
/// the early draft before review (contract §6, "`pull-request`: the early draft").
pub(crate) fn opened_draft(dir: &Path) -> Option<PlanPull> {
    crate::team_review::stored(dir)
        .and_then(|review| review.draft)
        .or_else(|| early_draft::pull(dir))
}

/// `draft` is `None` when the instruction says nothing about the draft state.
fn brief(dir: &Path, fallback: String, draft: Option<bool>) -> String {
    let Some(pull) = opened_draft(dir) else {
        return if draft == Some(true) {
            fallback.replacen("`gh pr create ", "`gh pr create --draft ", 1)
        } else {
            fallback
        };
    };
    let ready = match draft {
        Some(true) => ". Leave it as a draft".into(),
        Some(false) => format!(", then run `gh pr ready {}`", pull.number),
        None => String::new(),
    };
    format!(
        "The run already opened pull request #{} ({}). Read the pull request guide that the lines at the end name, and write the title and the description by its rules. Keep the current title when it meets them, and pass it to `--title`. Call done with `text` set to the description: ADLC checks it and saves it as the body file. Fix each problem that it names. Then run `gh pr edit {} --title \"…\" --body-file <body file>`{ready}. Never write a CI-skip marker; describe it in words instead. If the owner wrote text with a marker, ask before editing it. Keep the head at the certified commit. Do not merge. Call done without `text` so ADLC can check the open pull request.",
        pull.number, pull.url, pull.number,
    )
}

#[derive(Debug, Clone)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub head_ref: String,
    pub head_sha: String,
    pub state: String,
    pub merged: bool,
    /// GitHub marks the pull request as a draft. A host reply without the field reads as false.
    pub draft: bool,
    pub title: String,
    pub body: String,
}

#[cfg(test)]
pub(crate) use adlc_conformance::pull_server as host_fixture;
pub trait PullRequests {
    fn for_commit(&self, sha: &str) -> Result<Vec<PullRequest>, Refusal>;
    fn planning_for_commit(&self, _sha: &str) -> Result<Vec<Value>, Refusal> {
        Err(host_error("This host cannot read planning metadata."))
    }
    fn review_page(&self, _number: u64, _page: u8) -> Result<Vec<Value>, Refusal> {
        Err(host_error("This host cannot read reviews."))
    }
    /// The login of the user of ADLC's GitHub token, for the push notice.
    fn viewer_login(&self) -> Result<String, Refusal> {
        Err(host_error("This host cannot read the token's user."))
    }
    fn comment_bodies(&self, _number: u64) -> Result<Vec<String>, Refusal> {
        Err(host_error("This host cannot read comments."))
    }
    fn post_comment(&self, _number: u64, _body: &str) -> Result<(), Refusal> {
        Err(host_error("This host cannot post comments."))
    }
    /// Create or update the artifact `name` on pull request `number` with the JSON `body`.
    fn put_artifact(&self, _number: u64, _name: &str, _body: &Value) -> Result<Value, Refusal> {
        Err(host_error(
            "This host cannot publish pull request artifacts.",
        ))
    }
    /// The description of pull request `number`, empty when it has none.
    fn description(&self, _number: u64) -> Result<String, Refusal> {
        Err(host_error(
            "This host cannot read pull request descriptions.",
        ))
    }
    /// Set the description of pull request `number` to `body`.
    fn set_description(&self, _number: u64, _body: &str) -> Result<(), Refusal> {
        Err(host_error(
            "This host cannot edit pull request descriptions.",
        ))
    }
}
pub struct GitHubPullRequests(GitHub);
fn host_error(message: impl Into<String>) -> Refusal {
    Refusal::new(
        "pull-request-host",
        message,
        "Set GH_TOKEN to a GitHub read token (for example from `gh auth token`), or run `gh auth login`; check GITHUB_API_URL and origin, then call done.",
    )
}
/// A GitHub client for the origin repository, with the token of GH_TOKEN, GITHUB_TOKEN or
/// `gh auth token`. `error` builds the refusal for each failure.
pub(crate) fn github_for(top: &Path, error: impl Fn(String) -> Refusal) -> Result<GitHub, Refusal> {
    GitHubPullRequests::connect(top, error, "A GitHub token is missing.").map(|host| host.0)
}
impl GitHubPullRequests {
    pub fn from_env(top: &Path) -> Result<Self, Refusal> {
        Self::connect(top, host_error, "A GitHub read token is missing.")
    }

    fn connect(
        top: &Path,
        error: impl Fn(String) -> Refusal,
        missing_token: &str,
    ) -> Result<Self, Refusal> {
        let destination = resolve_destination(top, std::env::var("GITHUB_REPOSITORY").ok(), false)
            .map_err(|reason| error(reason.message().into()))?;
        let token = crate::github_token::lookup(&destination.host, top).map_err(|reason| {
            error(format!("{missing_token} No GH_TOKEN or GITHUB_TOKEN, and `gh auth token --hostname {}` failed: {reason}.", destination.host))
        })?;
        GitHub::new(destination.api, destination.repository, token)
            .map(Self)
            .map_err(|_| error("Cannot configure the GitHub pull-request check.".into()))
    }
}
impl PullRequests for GitHubPullRequests {
    fn planning_for_commit(&self, sha: &str) -> Result<Vec<Value>, Refusal> {
        self.planning_pulls(sha)
    }
    fn review_page(&self, number: u64, page: u8) -> Result<Vec<Value>, Refusal> {
        self.planning_reviews(number, page)
    }
    fn viewer_login(&self) -> Result<String, Refusal> {
        self.team_login()
    }
    fn comment_bodies(&self, number: u64) -> Result<Vec<String>, Refusal> {
        screenshots::comment_bodies(&self.0, number)
    }
    fn post_comment(&self, number: u64, body: &str) -> Result<(), Refusal> {
        screenshots::post_comment(&self.0, number, body)
    }
    fn put_artifact(&self, number: u64, name: &str, body: &Value) -> Result<Value, Refusal> {
        self.0
            .put_pull_request_artifact(number, name, body)
            .map_err(|error| host_error(error.message))
    }
    fn description(&self, number: u64) -> Result<String, Refusal> {
        let path = format!("/repos/{}/pulls/{number}", self.0.repository());
        let pull = self
            .0
            .api_call("GET", &path, None)
            .map_err(|error| host_error(error.message))?;
        match &pull["body"] {
            Value::String(body) if pull.is_object() => Ok(body.clone()),
            Value::Null if pull.is_object() => Ok(String::new()),
            _ => Err(host_error("GitHub returned an invalid pull request.")),
        }
    }
    fn set_description(&self, number: u64, body: &str) -> Result<(), Refusal> {
        let path = format!("/repos/{}/pulls/{number}", self.0.repository());
        self.0
            .api_call("PATCH", &path, Some(&json!({ "body": body })))
            .map(|_| ())
            .map_err(|error| host_error(error.message))
    }
    fn for_commit(&self, sha: &str) -> Result<Vec<PullRequest>, Refusal> {
        if !valid_commit(sha) {
            return Err(certificate_error());
        }
        let value = self
            .0
            .api_call(
                "GET",
                &format!(
                    "/repos/{}/commits/{sha}/pulls?per_page=100",
                    self.0.repository()
                ),
                None,
            )
            .map_err(|_| host_error("GitHub pull-request lookup failed."))?;
        let parse = |v: &Value| -> Option<PullRequest> {
            let state = v["state"].as_str()?;
            if !["open", "closed"].contains(&state) {
                return None;
            }
            let merged = if let Some(merged) = v.get("merged") {
                merged.as_bool()?
            } else {
                match v.get("merged_at")? {
                    Value::Null => false,
                    Value::String(time) if !time.is_empty() => true,
                    _ => return None,
                }
            };
            Some(PullRequest {
                number: v["number"].as_u64()?,
                url: v["html_url"].as_str()?.into(),
                head_ref: v["head"]["ref"].as_str()?.into(),
                head_sha: v["head"]["sha"].as_str()?.into(),
                state: state.into(),
                merged,
                draft: match v.get("draft") {
                    None | Some(Value::Null) => false,
                    Some(draft) => draft.as_bool()?,
                },
                title: v["title"].as_str()?.into(),
                body: match &v["body"] {
                    Value::Null => String::new(),
                    Value::String(body) => body.clone(),
                    _ => return None,
                },
            })
        };
        let values = value
            .as_array()
            .ok_or_else(|| host_error("GitHub returned an invalid pull-request list."))?;
        let mut pulls = Vec::new();
        for value in values {
            // A deleted fork leaves no head repository, so it cannot match.
            if value["head"]["repo"].is_null() {
                continue;
            }
            let repository = value["head"]["repo"]["full_name"]
                .as_str()
                .ok_or_else(|| host_error("GitHub returned no head repository."))?;
            if !repository.eq_ignore_ascii_case(self.0.repository()) {
                continue;
            }
            pulls.push(
                parse(value)
                    .ok_or_else(|| host_error("GitHub returned invalid pull-request fields."))?,
            );
        }
        Ok(pulls)
    }
}
pub fn repository_from_origin(url: &str) -> Option<String> {
    let (host, repository) = origin_parts(url)?;
    (host == "github.com").then_some(repository)
}

#[derive(Debug, PartialEq, Eq)]
enum DestinationError {
    MissingOrigin,
    ReadFailed,
    NeedsBinding,
    InvalidApiUrl,
    InvalidRepository,
}

impl DestinationError {
    fn message(&self) -> &'static str {
        match self {
            Self::MissingOrigin => {
                "No origin is configured. Add it with `git remote add origin <url of the GitHub repository>`, fetch it with `git fetch origin`, and set its head with `git remote set-head origin --auto`, then retry."
            }
            Self::ReadFailed => {
                "Cannot read origin destinations safely; repair the git configuration and retry."
            }
            Self::NeedsBinding => {
                "Set GITHUB_API_URL and an explicit repository for local, ambiguous, or mismatched origin destinations before retrying."
            }
            Self::InvalidApiUrl => "Invalid GitHub API URL; check GITHUB_API_URL.",
            Self::InvalidRepository => "Invalid GitHub repository; specify owner/name and retry.",
        }
    }
}

struct Destination {
    api: String,
    host: String,
    repository: String,
}

/// Where doctor checks GitHub access: the same destination the pull-request step reads.
pub(crate) enum GitHubDestination {
    Repository {
        api: String,
        host: String,
        repository: String,
    },
    /// No repository to read. Doctor still checks for a token for this host.
    NoRepository { host: String, why: &'static str },
    /// The configuration is wrong; the text names the fix.
    Invalid(&'static str),
}

/// The token host for `GITHUB_API_URL`, or github.com.
pub(crate) fn env_token_host() -> String {
    let api = std::env::var("GITHUB_API_URL")
        .ok()
        .filter(|value| !value.is_empty());
    token_host(Some(api.as_deref().unwrap_or("https://api.github.com")))
        .unwrap_or_else(|| "github.com".into())
}

pub(crate) fn github_destination(top: &Path) -> GitHubDestination {
    match resolve_destination(top, std::env::var("GITHUB_REPOSITORY").ok(), false) {
        Ok(destination) => GitHubDestination::Repository {
            api: destination.api,
            host: destination.host,
            repository: destination.repository,
        },
        Err(error @ (DestinationError::MissingOrigin | DestinationError::NeedsBinding)) => {
            let host = env_token_host();
            let why = if error == DestinationError::MissingOrigin {
                "no origin"
            } else {
                "origin names no single GitHub repository; set GITHUB_API_URL and GITHUB_REPOSITORY to check one"
            };
            GitHubDestination::NoRepository { host, why }
        }
        Err(error) => GitHubDestination::Invalid(error.message()),
    }
}

// These Git queries only read configuration. Use the same preflight, environment,
// rewrites, and trusted executable as publication; never run a transport helper.
fn origin_destinations(top: &Path) -> Result<Vec<String>, DestinationError> {
    let read = |args: &[&str]| -> Result<String, DestinationError> {
        let mut command =
            adlc_evidence::git_publish_command(top).map_err(|_| DestinationError::ReadFailed)?;
        let output = command
            .args(args)
            .output()
            .map_err(|_| DestinationError::ReadFailed)?;
        if !output.status.success() {
            return Err(DestinationError::ReadFailed);
        }
        String::from_utf8(output.stdout).map_err(|_| DestinationError::ReadFailed)
    };
    let remotes = adlc_evidence::reuse_remotes(top, || read(&["remote"]))?;
    if !remotes.iter().any(|remote| remote == "origin") {
        return Err(DestinationError::MissingOrigin);
    }
    let fetch = read(&["remote", "get-url", "--all", "origin"])?;
    let push = read(&["remote", "get-url", "--push", "--all", "origin"])?;
    let urls: Vec<_> = fetch
        .lines()
        .chain(push.lines())
        .map(str::to_owned)
        .collect();
    if urls.len() < 2 || urls.iter().any(|url| url.is_empty() || url.contains('\0')) {
        return Err(DestinationError::ReadFailed);
    }
    Ok(urls)
}

/// The `<owner>/<repo>` that origin names, when all its fetch and push URLs name the same
/// repository on github.com. Run grants bind to it (contract §12, "Run grants").
pub(crate) fn origin_repository(top: &Path) -> Option<String> {
    let urls = origin_destinations(top).ok()?;
    let mut bindings = urls.iter().map(|url| origin_parts(url));
    let (host, repository) = bindings.next().flatten()?;
    let same = bindings.all(|candidate| {
        candidate.is_some_and(|(other_host, other_repo)| {
            host.eq_ignore_ascii_case(&other_host) && repository.eq_ignore_ascii_case(&other_repo)
        })
    });
    (same && host.eq_ignore_ascii_case("github.com")).then_some(repository)
}

/// Whether origin has a GitHub destination, without looking up credentials.
pub(crate) fn has_github_origin(top: &Path) -> bool {
    let Ok(urls) = origin_destinations(top) else {
        return false;
    };
    // An explicit API binding can make a local origin publishable, but it is not a GitHub remote.
    urls.iter().any(|url| !adlc_evidence::local_url(url))
        && destination_from_urls(&urls, std::env::var("GITHUB_REPOSITORY").ok(), false).is_ok()
}

fn resolve_destination(
    top: &Path,
    explicit_repo: Option<String>,
    prefer_explicit: bool,
) -> Result<Destination, DestinationError> {
    let urls = origin_destinations(top)?;
    destination_from_urls(&urls, explicit_repo, prefer_explicit)
}

fn destination_from_urls(
    urls: &[String],
    explicit_repo: Option<String>,
    prefer_explicit: bool,
) -> Result<Destination, DestinationError> {
    let mut bindings = urls.iter().map(|url| origin_parts(url));
    let first = bindings.next().flatten();
    let binding = first.filter(|(host, repo)| {
        bindings.all(|candidate| {
            candidate.is_some_and(|(other_host, other_repo)| {
                host.eq_ignore_ascii_case(&other_host) && repo.eq_ignore_ascii_case(&other_repo)
            })
        })
    });
    let api = std::env::var("GITHUB_API_URL")
        .ok()
        .filter(|value| !value.is_empty());
    if api.is_none()
        && binding
            .as_ref()
            .is_none_or(|(host, _)| host != "github.com")
    {
        return Err(DestinationError::NeedsBinding);
    }
    if binding.is_none() && (api.is_none() || explicit_repo.as_deref().is_none_or(str::is_empty)) {
        return Err(DestinationError::NeedsBinding);
    }
    let repository = if prefer_explicit {
        explicit_repo.or_else(|| binding.map(|(_, repo)| repo))
    } else {
        binding.map(|(_, repo)| repo).or(explicit_repo)
    }
    .filter(|repo| valid_repository(repo))
    .ok_or(DestinationError::InvalidRepository)?;
    let api = api.unwrap_or_else(|| "https://api.github.com".into());
    let host = token_host(Some(&api)).ok_or(DestinationError::InvalidApiUrl)?;
    // Validate the complete URL before obtaining any credential.
    GitHub::new(
        api.clone(),
        repository.clone(),
        adlc_evidence::Secret::new("synthetic".into()),
    )
    .map_err(|_| DestinationError::InvalidApiUrl)?;
    Ok(Destination {
        api,
        host,
        repository,
    })
}

pub fn verification_destination(
    top: &Path,
    repository: &str,
) -> Result<(String, String), &'static str> {
    let destination = resolve_destination(top, Some(repository.to_owned()), true)
        .map_err(|error| error.message())?;
    Ok((destination.api, destination.host))
}

fn origin_parts(url: &str) -> Option<(String, String)> {
    if adlc_evidence::local_url(url) {
        return None;
    }
    let (authority, path) = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("ssh://"))
    {
        rest.split_once('/')?
    } else {
        let (authority, path) = url.split_once(':')?;
        if authority.contains('/') {
            return None;
        }
        (authority, path)
    };
    let authority = if let Some((user, host)) = authority.split_once('@') {
        valid_origin_user(user).then_some(())?;
        host
    } else {
        authority
    };
    let host = hostname(authority)?;
    // A nonstandard remote port may name a different instance, even on the
    // same hostname. Require an explicit API and repository for that case.
    let port = if let Some(rest) = authority.strip_prefix("[::1]") {
        rest.strip_prefix(':')
    } else {
        authority.rsplit_once(':').map(|(_, port)| port)
    };
    if url.starts_with("https://") && port.is_some_and(|port| port != "443")
        || url.starts_with("ssh://") && port.is_some_and(|port| port != "22")
    {
        return None;
    }
    let path = path.strip_suffix(".git").unwrap_or(path);
    valid_repository(path).then(|| (host, path.into()))
}

fn valid_repository(repository: &str) -> bool {
    let parts: Vec<_> = repository.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && ![".", ".."].contains(part)
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
}

fn valid_origin_user(user: &str) -> bool {
    !user.is_empty()
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

fn hostname(authority: &str) -> Option<String> {
    if let Some(rest) = authority.strip_prefix("[::1]") {
        return (rest.is_empty()
            || rest.strip_prefix(':').is_some_and(|port| {
                !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
            }))
        .then(|| "::1".into());
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) if !port.is_empty() => (host, port),
        Some(_) => return None,
        None => (authority, ""),
    };
    if host.is_empty()
        || (!port.is_empty() && !port.bytes().all(|b| b.is_ascii_digit()))
        || host.split('.').any(|part| {
            part.is_empty()
                || part.starts_with('-')
                || part.ends_with('-')
                || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

fn token_host(api: Option<&str>) -> Option<String> {
    let (scheme, rest) = api?.split_once("://")?;
    let authority = rest.split('/').next()?;
    let host = hostname(authority)?;
    if scheme != "https"
        && !(scheme == "http" && ["localhost", "127.0.0.1", "::1"].contains(&host.as_str()))
    {
        return None;
    }
    let port = if authority.starts_with("[::1]") {
        authority.strip_prefix("[::1]").unwrap().strip_prefix(':')
    } else {
        authority.split_once(':').map(|(_, port)| port)
    };
    if port.is_some_and(|port| port.parse::<u16>().ok().is_none_or(|value| value == 0)) {
        return None;
    }
    Some(
        if scheme == "https" && authority.eq_ignore_ascii_case("api.github.com") {
            "github.com".into()
        } else {
            authority.to_ascii_lowercase()
        },
    )
}
fn read_git(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    let mut command = adlc_evidence::git_read_command(top).map_err(|e| host_error(e.next))?;
    let output = command
        .args(args)
        .output()
        .map_err(|e| host_error(format!("Cannot run git: {e}. Fix the cause, then retry.")))?;
    if !output.status.success() {
        return Err(host_error("Cannot read the run branch from git."));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().into())
}
/// Settle the issue comment with the list that the agent sent on `done` at `pull-request`.
/// Returns the notice for the reply.
pub(crate) fn submit_issue_comment(
    top: &Path,
    dir: &Path,
    eval: bool,
    issue: Option<&crate::state::NamedIssue>,
    input: &Value,
) -> Result<String, Refusal> {
    let refuse = |message: &str, next: &str| Refusal::new("issue-comment", message, next);
    let settings = Settings::load_for_state(eval, dir)?;
    let Some(issue) = issue_comment::applies(settings.pull_request_issue_comment, eval, issue)
    else {
        return Err(refuse(
            "This run posts no issue comment: pullRequest.issueComment is off, or the run names no issue.",
            "Call done with `text` set to the description, or without `text` to check the open pull request.",
        ));
    };
    let pull: Value = std::fs::read(dir.join("pull-request.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| {
            refuse(
                "ADLC has not found the open pull request yet.",
                "Call done without `text`, so ADLC checks the pull request, then send the list.",
            )
        })?;
    let pull = PullRequest {
        number: pull["number"].as_u64().unwrap_or_default(),
        url: pull["url"].as_str().unwrap_or_default().into(),
        head_ref: pull["headRef"].as_str().unwrap_or_default().into(),
        head_sha: pull["headSha"].as_str().unwrap_or_default().into(),
        state: "open".into(),
        merged: false,
        draft: false,
        title: String::new(),
        body: String::new(),
    };
    let host = GitHubPullRequests::from_env(top)?;
    let origin = host.0.repository().to_owned();
    issue_comment::submit(dir, issue, &pull, input, &host, Some(&origin))
}

pub fn step() -> Step {
    Step {
        id: "pull-request",
        instruction: "Write the pull request title and description. First read the pull request guide that the lines at the end name: it holds the repository's template, the spec link, the caveats to state and the owner's rules. Title: follow the repository's title format, from its contributing docs or recent merged titles; without one, use `type(scope): summary`, lowercase and imperative, with no final period. Then apply the repository's title rule, then the owner's title rule, when lines name them; the repository's format and its title rule win over the owner's rule. Try once; do not ask. Description: follow the guide. Call done with `text` set to the description. ADLC checks it and saves it as the body file that the lines at the end name. Fix each problem that it names and call done with `text` again. Then run `gh pr create --head <branch> --title \"…\" --body-file <body file>`, using the run's branch. For an empty description, run `gh pr edit N --body-file <body file>`. Never write a CI-skip marker; describe it in words instead. Never take a screenshot or build a page, server or browser script for one; the guide says who takes it. Keep the head at the certified commit. Do not merge. Call done without `text` so ADLC can check the open pull request. Keep any existing title or description unless it has a marker or breaks the guide's rules; ask the owner before changing either for any other reason. If the owner wrote text with a marker, ask before editing it.",
        may_write: &[],
        why: "The reviewed change needs an open pull request with a description, waiting for its owner.",
        check,
        dispatch: None,
    }
}
fn not_ready(message: impl Into<String>, next: impl Into<String>) -> Outcome {
    Outcome::NotReady {
        message: message.into(),
        next: next.into(),
    }
}

fn config_refusal(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "config",
        error.to_string(),
        "Fix .adlc/config.json, then retry.",
    )
}

pub(crate) fn repository_skip_tokens(config: &Value) -> Result<Vec<String>, Refusal> {
    adlc_paths::config::pull_request_skip_tokens(config).map_err(config_refusal)
}

/// The config of the run base that `state` records, or `None` without a recorded base.
pub(crate) fn run_base_config(
    top: &Path,
    state_dir: &Path,
    state: &Value,
) -> Result<Option<Value>, Refusal> {
    use crate::signals;
    let saved = serde_json::from_value::<Option<state::SignalBase>>(state["signal_base"].clone())
        .map_err(|_| host_error("Restore the run's base in state.json, then call done."))?;
    let base = if saved.is_none()
        && !state_dir
            .join("base")
            .try_exists()
            .map_err(config_refusal)?
    {
        None
    } else {
        signals::recorded_run_base(top, state_dir, saved.as_ref())?
    };
    signals::base_config(top, base.as_deref())?
        .map(|text| {
            serde_json::from_slice(&text)
                .map_err(|e| config_refusal(format!("Invalid .adlc/config.json: {e}.")))
        })
        .transpose()
}

fn configured_skip_tokens(ctx: &CheckCtx, base: Option<&Value>) -> Result<Vec<String>, Refusal> {
    let working = crate::signals::config(ctx.top)
        .map_err(|e| config_refusal(format!("Cannot read .adlc/config.json: {e}.")))?
        .map(|text| {
            serde_json::from_str::<Value>(&text)
                .map_err(|e| config_refusal(format!("Invalid .adlc/config.json: {e}.")))
        })
        .transpose()?;
    let mut tokens = Vec::new();
    for config in [base, working.as_ref()].into_iter().flatten() {
        tokens.extend(repository_skip_tokens(config)?);
    }
    Ok(tokens)
}

/// The commit that the run's last statement certifies, when it is a certificate.
pub(crate) fn certified_commit(top: &Path, run: &str) -> Option<String> {
    let chain = adlc_evidence::read_chain(top, run).ok()?;
    let statement: adlc_evidence::Statement = chain
        .last()
        .and_then(|(_, bytes)| serde_json::from_slice(bytes).ok())?;
    if !["certificate", "minimal"].contains(&statement.predicate.step.as_str()) {
        return None;
    }
    statement
        .subject
        .first()
        .map(|subject| subject.digest.git_commit.clone())
        .filter(|sha| valid_commit(sha))
}

/// Whether `commit` holds the file `path`.
pub(crate) fn commit_has(top: &Path, commit: &str, path: &str) -> bool {
    valid_commit(commit)
        && adlc_evidence::git_read_command(top).is_ok_and(|mut command| {
            command
                .args(["cat-file", "-e", &format!("{commit}:{path}")])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
}

/// The web URL of `path` at `commit` on the repository's host, when origin names one. The path
/// is percent-encoded.
pub(crate) fn blob_url(top: &Path, commit: &str, path: &str) -> Option<String> {
    let destination =
        resolve_destination(top, std::env::var("GITHUB_REPOSITORY").ok(), false).ok()?;
    Some(format!(
        "https://{}/{}/blob/{commit}/{}",
        destination.host,
        destination.repository,
        follow_ups::percent_path(path)
    ))
}

/// The web URL that shows the repository file or folder `path` at `commit`, for a reader: a
/// rendered file such as Markdown gets `?plain=1`, so its lines show, and a folder gets its
/// tree view. `None` when origin names no host or `commit` holds no such path.
pub(crate) fn view_url(top: &Path, commit: &str, path: &str) -> Option<String> {
    if !valid_commit(commit) {
        return None;
    }
    let kind = adlc_evidence::git_read_command(top)
        .ok()
        .and_then(|mut command| {
            let output = command
                .args(["cat-file", "-t", &format!("{commit}:{path}")])
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()?;
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
        })?;
    let blob = blob_url(top, commit, path)?;
    match kind.as_str() {
        "tree" => Some(blob.replacen("/blob/", "/tree/", 1)),
        "blob" if follow_ups::rendered(path) => Some(format!("{blob}?plain=1")),
        "blob" => Some(blob),
        _ => None,
    }
}

fn has_skip_marker(text: &str, configured: &[String]) -> bool {
    const BUILTIN: &[&str] = &[
        "[skip ci]",
        "[ci skip]",
        "[no ci]",
        "[skip actions]",
        "[actions skip]",
        "***no_ci***",
    ];
    let normalized = normalize_skip_text(text);
    BUILTIN
        .iter()
        .copied()
        .chain(configured.iter().map(String::as_str))
        .any(|token| normalized.contains(token))
        || text.split(['\r', '\n']).any(|line| {
            let line = line.trim().to_ascii_lowercase();
            line.strip_prefix("skip-checks:").map(str::trim_start) == Some("true")
        })
}

pub(crate) fn valid_commit(sha: &str) -> bool {
    adlc_evidence::object_id(sha)
}

fn certificate_error() -> Refusal {
    Refusal::new(
        "pull-request-certificate",
        "The certificate has no valid subject commit.",
        "Restore the certificate with a full lowercase hexadecimal commit, then call done.",
    )
}
/// The file that records an open base-sync conflict in the run folder.
pub(crate) const BASE_SYNC_CONFLICT_FILE: &str = "base-sync-conflict.json";

fn clear_base_sync_conflict(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(BASE_SYNC_CONFLICT_FILE));
}

/// The reply time the check needs to go on after ADLC pushed an update merge. The rest of
/// the check can make several host calls of 30 s each and still needs time to answer.
const BASE_SYNC_CONTINUE_TIME: std::time::Duration = std::time::Duration::from_secs(90);

/// Whether the check can go on with the pushed head in the same call. The head must be an
/// update merge over the certified commit, checked locally, and enough reply time must remain.
fn continue_after_base_sync(top: &Path, new_head: &str, certified: &str) -> bool {
    let enough_time =
        || crate::timing::reply_time_left().is_none_or(|left| left >= BASE_SYNC_CONTINUE_TIME);
    enough_time() && crate::run_merge::updates_certified(top, new_head, certified) && enough_time()
}

/// The conflicting files of an open base-sync conflict, or `None` when no conflict is open.
pub(crate) fn base_sync_conflict_files(dir: &Path) -> Option<Vec<String>> {
    if !dir.join(BASE_SYNC_CONFLICT_FILE).exists() {
        return None;
    }
    let value: Value =
        serde_json::from_slice(&std::fs::read(dir.join(BASE_SYNC_CONFLICT_FILE)).ok()?)
            .unwrap_or_else(|_| json!({}));
    Some(
        value["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| file.as_str().map(str::to_owned))
            .collect(),
    )
}

/// The default branch name recorded for an open base-sync conflict, or `None` when no
/// conflict is open or its record has no default branch.
pub(crate) fn base_sync_conflict_default(dir: &Path) -> Option<String> {
    if !dir.join(BASE_SYNC_CONFLICT_FILE).exists() {
        return None;
    }
    let value: Value =
        serde_json::from_slice(&std::fs::read(dir.join(BASE_SYNC_CONFLICT_FILE)).ok()?)
            .unwrap_or_else(|_| json!({}));
    value["default"].as_str().map(str::to_owned)
}

fn log_base_sync(
    dir: &Path,
    result: &str,
    certified: &str,
    default_tip: Option<&str>,
    head: Option<&str>,
    files: &[String],
    ms: u64,
) -> Result<(), Refusal> {
    let files: Vec<&str> = files.iter().take(50).map(String::as_str).collect();
    state::append_log(
        dir,
        &json!({
            "ts": crate::engine::now_millis(),
            "event": "base-sync",
            "step": "pull-request",
            "result": result,
            "certified": certified,
            "defaultTip": default_tip,
            "head": head,
            "files": files,
            "ms": ms,
        }),
    )
    .map_err(|_| host_error("Make log.jsonl writable, then call done."))
}

fn base_sync_resolution_logged(dir: &Path, head: &str) -> bool {
    std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .any(|line| {
            line["event"] == "base-sync"
                && line["result"] == "resolved"
                && line["head"].as_str() == Some(head)
        })
}

fn log_resolution(
    dir: &Path,
    found: &Resolution,
    certified: &str,
    default_tip: Option<&str>,
) -> Result<(), Refusal> {
    clear_base_sync_conflict(dir);
    if base_sync_resolution_logged(dir, &found.commit) {
        return Ok(());
    }
    log_base_sync(
        dir,
        "resolved",
        certified,
        default_tip,
        Some(&found.commit),
        &found.conflicted,
        0,
    )
}

fn base_sync_conflict_refusal(
    dir: &Path,
    number: u64,
    draft: bool,
    default: &str,
    default_tip: &str,
    files: &[String],
) -> Result<Outcome, Refusal> {
    let record = json!({
        "schema": "adlc.base-sync-conflict/1",
        "default": default,
        "defaultTip": default_tip,
        "files": files,
    });
    std::fs::write(dir.join(BASE_SYNC_CONFLICT_FILE), format!("{record}\n"))
        .map_err(|_| host_error("Make the run folder writable, then call done."))?;
    let list = files.join(", ");
    let resolve = format!(
        "Run `git merge origin/{default}` in the run's checkout. Resolve only the conflicting files: {list}. Then commit the resolution with a plain commit (`git commit -a -m \"…\"` or `git commit -a --no-edit`), run a plain push (`git push origin HEAD`), and call done. If the conflict is hard, run `git merge --abort` and report the blocker to the owner."
    );
    if draft {
        Ok(not_ready(
            format!(
                "The run branch conflicts with origin's `{default}` branch in: {list}. ADLC did not update the branch, and pull request {number} stays a draft."
            ),
            resolve,
        ))
    } else {
        log_draft_undo(dir, number)?;
        Ok(not_ready(
            format!(
                "The run branch conflicts with origin's `{default}` branch in: {list}. ADLC did not update the branch, and pull request {number} is ready for review."
            ),
            format!(
                "Run `gh pr ready {number} --undo` to keep the pull request a draft. {resolve}"
            ),
        ))
    }
}

/// Whether the local resolution commit already merges `default_tip` over the update merge
/// `target` that origin's run branch holds, so only its push is missing.
fn local_resolution_needs_push(
    top: &Path,
    resolution: Option<&Resolution>,
    target: &str,
    default_tip: &str,
) -> bool {
    let Some(found) = resolution else {
        return false;
    };
    read_git(top, &["rev-parse", &format!("{}^1", found.commit)])
        .is_ok_and(|parent| parent == target)
        && crate::signals::is_ancestor(top, default_tip, &found.commit).unwrap_or(false)
}

/// Moves the local checkout from the certified commit to the earlier update merge `target`
/// that origin's run branch holds, so the agent's resolution builds on that merge.
fn prepare_conflict_checkout(
    top: &Path,
    branch: &str,
    certified: &str,
    target: &str,
) -> Result<(), String> {
    if target == certified {
        return Ok(());
    }
    let local = read_git(top, &["rev-parse", "HEAD"]).map_err(|refusal| refusal.message)?;
    if local == target {
        return Ok(());
    }
    let reference = format!("refs/heads/{branch}");
    let on_branch = read_git(top, &["symbolic-ref", "--quiet", "HEAD"])
        .ok()
        .as_deref()
        == Some(reference.as_str());
    if !on_branch || local != certified {
        return Err(format!("the checkout is not on `{branch}` at {certified}"));
    }
    let mut command = adlc_evidence::git_checkout_command(top)
        .map_err(|error| format!("{} {}", error.message, error.next))?;
    let output = command
        .args(["reset", "--quiet", "--keep", target])
        .output()
        .map_err(|error| format!("cannot run git reset: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git reset --keep failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn resolution_at(
    top: &Path,
    certified: &str,
    commit: &str,
    default_tip: &str,
) -> Option<Resolution> {
    resolution::find(top, certified, commit, default_tip)
        .ok()
        .flatten()
}

pub fn check(ctx: &CheckCtx) -> Outcome {
    if !ctx.on_done {
        return not_ready(
            "The pull request has not been checked.",
            "Call done to check the pull request.",
        );
    }
    let settings = match Settings::load_for_state(ctx.eval.is_some(), ctx.state_dir) {
        Ok(settings) => settings,
        Err(error) => return not_ready(error.message, error.next),
    };
    if ctx
        .eval
        .map_or(settings.pull_request_hold, |m| m.holds_pull_request())
    {
        return Outcome::PullRequestHeld;
    }
    match GitHubPullRequests::from_env(ctx.top) {
        Ok(host) => check_with(ctx, &host, &settings),
        Err(error) => not_ready(error.message, error.next),
    }
}
pub fn check_with(ctx: &CheckCtx, host: &dyn PullRequests, settings: &Settings) -> Outcome {
    if !ctx.on_done {
        return not_ready(
            "The pull request has not been checked.",
            "Call done to check the pull request.",
        );
    }
    if ctx
        .eval
        .map_or(settings.pull_request_hold, |m| m.holds_pull_request())
    {
        return Outcome::Pass;
    }
    let result = || -> Result<Outcome, Refusal> {
        let state: Value = serde_json::from_slice(
            &std::fs::read(ctx.state_dir.join("state.json"))
                .map_err(|_| host_error("Restore the run's state.json, then call done."))?,
        )
        .map_err(|_| host_error("Restore the run's state.json, then call done."))?;
        let branch = state["branch"]
            .as_str()
            .ok_or_else(|| host_error("Check out a named branch and start a new run."))?;
        let chain = adlc_evidence::read_chain(ctx.top, ctx.run)
            .map_err(|e| Refusal::new("evidence", e.message, e.next))?;
        let statement: adlc_evidence::Statement = chain
            .last()
            .and_then(|(_, bytes)| serde_json::from_slice(bytes).ok())
            .ok_or_else(|| host_error("Finish certification before checking the pull request."))?;
        if !["certificate", "minimal"].contains(&statement.predicate.step.as_str()) {
            return Ok(not_ready(
                "The run is not certified yet.",
                "Finish the checked steps and certificate, then call done.",
            ));
        }
        let certified = statement
            .subject
            .first()
            .map(|subject| subject.digest.git_commit.as_str())
            .filter(|sha| valid_commit(sha))
            .ok_or_else(certificate_error)?;
        let head = read_git(ctx.top, &["rev-parse", "HEAD"])?;
        let branch_head = read_git(ctx.top, &["rev-parse", &format!("refs/heads/{branch}")])?;
        let mut tip_cache: Option<String> = None;
        let mut resolution: Option<Resolution> = None;
        if head != certified || branch_head != certified {
            let mut accepted = false;
            if head == branch_head {
                tip_cache = crate::reopen::default_tip(ctx.top);
                if head != certified
                    && tip_cache.as_deref().is_some_and(|tip| {
                        adlc_evidence::is_update_merge(ctx.top, &head, certified, tip)
                            .unwrap_or(false)
                    })
                {
                    accepted = true;
                } else if let Some(found) = tip_cache
                    .as_deref()
                    .and_then(|tip| resolution_at(ctx.top, certified, &head, tip))
                {
                    match found.tier {
                        Tier::Outside => {
                            return Ok(not_ready(
                                "The conflict resolution changes files outside the conflict.",
                                format!(
                                    "Redo the merge with only the conflict resolution, or restore the certified commit with `git reset --keep {certified}`, then call done."
                                ),
                            ));
                        }
                        Tier::Mechanical | Tier::Edited => {
                            resolution = Some(found);
                            accepted = true;
                        }
                    }
                }
            }
            if !accepted {
                return Ok(not_ready(
                    "HEAD moved after the certificate.",
                    format!(
                        "Restore the certified commit {certified} on {branch} (review changes before git reset), or start a new run; then call done."
                    ),
                ));
            }
        }
        let pulls = host.for_commit(certified)?;
        let matching: Vec<_> = pulls
            .iter()
            .filter(|p| p.head_ref == branch)
            .cloned()
            .collect();
        let body_file = crate::path_text::run_path(&ctx.state_dir.join(guide::BODY_FILE));
        let body_file = body_file.display();
        let describe = format!(
            "Call done with `text` set to the description; ADLC checks it and saves it as `{body_file}`. Then run"
        );
        // A run on an unmerged parent branch targets that branch (contract §6, "`pull-request`").
        let base_flag = crate::signals::active_stack(ctx.top, ctx.state_dir, &head)
            .map(|stack| format!("--base {} ", stack.branch))
            .unwrap_or_default();
        let Some(mut pr) = matching
            .iter()
            .find(|p| p.state == "open" && !p.merged)
            .cloned()
            .or_else(|| matching.iter().find(|p| p.merged).cloned())
        else {
            return Ok(not_ready(
                "No pull request has this run's branch as its head.",
                format!(
                    "{describe} `gh pr create {base_flag}--head {branch} --title \"…\" --body-file {body_file}`, then call done."
                ),
            ));
        };
        let pulled_head = pr.head_sha.clone();
        if pr.merged {
            return Ok(Outcome::Ask {
                questions: vec![Question {
                    id: "pull-request-merged".into(),
                    text: format!(
                        "Pull request {} was merged. Stop this run and inspect the merged change.",
                        pr.number
                    ),
                    options: vec!["stop".into()],
                    recommended: None,
                    reason: None,
                    ..Default::default()
                }],
            });
        }
        // A ready pull request retires an earlier draft request, so a later draft made by the
        // owner stays as it is.
        if !pr.draft && draft_undo_logged(ctx.state_dir, pr.number) {
            clear_draft_undo(ctx.state_dir, pr.number)?;
        }
        // ADLC's close-time merge of an update from the default branch keeps the certified
        // change (contract §9.3, "The run branch"). A conflict resolution merge over it is
        // accepted too (contract §6, "Conflict resolutions after the certificate").
        let mut pr_resolution: Option<Resolution> = None;
        if pr.head_sha != certified
            && !crate::run_merge::updates_certified(ctx.top, &pr.head_sha, certified)
        {
            if tip_cache.is_none() {
                tip_cache = crate::reopen::default_tip(ctx.top);
            }
            let found = tip_cache
                .as_deref()
                .and_then(|tip| resolution_at(ctx.top, certified, &pr.head_sha, tip));
            match found {
                Some(found) if found.tier == Tier::Outside => {
                    return Ok(not_ready(
                        "The pull request head holds a conflict resolution that changes files outside the conflict.",
                        format!(
                            "Redo the merge with only the conflict resolution, or restore origin's `{branch}` at `{certified}` with `git reset --keep {certified}`, then call done."
                        ),
                    ));
                }
                Some(found) => pr_resolution = Some(found),
                None => {
                    return Ok(not_ready(
                        "The pull request head differs from the certified commit.",
                        format!(
                            "Ask the owner to restore origin's `{branch}` at `{certified}` with a push, then call done."
                        ),
                    ));
                }
            }
        }
        // An open design change, or an Appendix check that changed after the plan approval,
        // keeps the pull request a draft until the owner decides (contract §6, "Review: design
        // changes", and §4, "Appendix checks at build"). A ready pull request keeps them as built
        // only when it was ready at the last feedback round and that round knew every one.
        let checks = crate::build_steps::held_checks(ctx);
        let ids = crate::review_findings::decision_ids(ctx.state_dir);
        // A failed step (verified on the run base or continued by the owner) holds the draft too.
        let on_base = crate::statements::has_continued_failed_step(ctx.top, ctx.run);
        let resolution_tier = resolution
            .as_ref()
            .map(|found| found.tier)
            .into_iter()
            .chain(pr_resolution.as_ref().map(|found| found.tier))
            .max();
        if let Some(found) = resolution.as_ref().or(pr_resolution.as_ref()) {
            if tip_cache.is_none() {
                tip_cache = crate::reopen::default_tip(ctx.top);
            }
            log_resolution(ctx.state_dir, found, certified, tip_cache.as_deref())?;
        }
        if resolution_tier == Some(Tier::Edited) && !pr.draft {
            log_draft_undo(ctx.state_dir, pr.number)?;
            return Ok(not_ready(
                format!(
                    "Pull request {} is ready for review, but the run branch holds an edited conflict resolution that ADLC has not checked.",
                    pr.number
                ),
                format!(
                    "Run `gh pr ready {} --undo` to keep it a draft, then call done.",
                    pr.number
                ),
            ));
        }
        let expected = expected_draft(ctx.state_dir, &checks, on_base, settings.pull_request_draft);
        if expected == Some(false) {
            let stack = crate::signals::active_stack(ctx.top, ctx.state_dir, &head);
            if stack.is_some() {
                clear_base_sync_conflict(ctx.state_dir);
                log_base_sync(
                    ctx.state_dir,
                    "skipped",
                    certified,
                    None,
                    Some(&head),
                    &[],
                    0,
                )?;
            } else {
                match adlc_evidence::has_origin(ctx.top) {
                    Ok(false) => {}
                    Ok(true) => {
                        let (sync, ms) = crate::timing::phase("base-sync", || {
                            let at = adlc_base::clock::now();
                            let result = adlc_evidence::sync_run_branch(ctx.top, branch, certified);
                            let ms = adlc_base::clock::since(at)
                                .as_millis()
                                .min(u64::MAX as u128) as u64;
                            (result, ms)
                        });
                        match sync {
                            Ok(adlc_evidence::BaseSync::Current) => {
                                clear_base_sync_conflict(ctx.state_dir);
                                log_base_sync(
                                    ctx.state_dir,
                                    "current",
                                    certified,
                                    None,
                                    Some(&head),
                                    &[],
                                    ms,
                                )?;
                            }
                            Ok(adlc_evidence::BaseSync::Updated {
                                head: new_head,
                                default_tip,
                                files,
                            }) => {
                                clear_base_sync_conflict(ctx.state_dir);
                                log_base_sync(
                                    ctx.state_dir,
                                    "updated",
                                    certified,
                                    Some(&default_tip),
                                    Some(&new_head),
                                    &files,
                                    ms,
                                )?;
                                if !continue_after_base_sync(ctx.top, &new_head, certified) {
                                    return Ok(not_ready(
                                        "ADLC updated the branch.",
                                        "ADLC updated the branch; call done again.",
                                    ));
                                }
                                pr.head_sha = new_head;
                            }
                            Ok(adlc_evidence::BaseSync::Conflict {
                                default,
                                default_tip,
                                head: sync_head,
                                files,
                            }) => {
                                if local_resolution_needs_push(
                                    ctx.top,
                                    resolution.as_ref(),
                                    &sync_head,
                                    &default_tip,
                                ) {
                                    log_base_sync(
                                        ctx.state_dir,
                                        "conflict",
                                        certified,
                                        Some(&default_tip),
                                        None,
                                        &files,
                                        ms,
                                    )?;
                                    let message = format!(
                                        "The conflict resolution on `{branch}` is committed locally but not yet on origin, so origin's `{branch}` branch still conflicts with origin's `{default}` branch."
                                    );
                                    return Ok(if pr.draft {
                                        not_ready(
                                            message,
                                            "Run `git push origin HEAD`, then call done.",
                                        )
                                    } else {
                                        log_draft_undo(ctx.state_dir, pr.number)?;
                                        not_ready(
                                            format!(
                                                "{message} Pull request {} is ready for review.",
                                                pr.number
                                            ),
                                            format!(
                                                "Run `gh pr ready {} --undo` to keep the pull request a draft, then run `git push origin HEAD`, then call done.",
                                                pr.number
                                            ),
                                        )
                                    });
                                }
                                if let Err(why) = prepare_conflict_checkout(
                                    ctx.top, branch, certified, &sync_head,
                                ) {
                                    return Ok(not_ready(
                                        format!(
                                            "ADLC could not prepare the checkout for the conflict with origin's `{default}` branch: {why}."
                                        ),
                                        format!(
                                            "Check out `{branch}` at {certified} with a clean working tree, then call done."
                                        ),
                                    ));
                                }
                                log_base_sync(
                                    ctx.state_dir,
                                    "conflict",
                                    certified,
                                    Some(&default_tip),
                                    None,
                                    &files,
                                    ms,
                                )?;
                                return base_sync_conflict_refusal(
                                    ctx.state_dir,
                                    pr.number,
                                    pr.draft,
                                    &default,
                                    &default_tip,
                                    &files,
                                );
                            }
                            Ok(adlc_evidence::BaseSync::Failed) | Err(_) => {
                                log_base_sync(
                                    ctx.state_dir,
                                    "failed",
                                    certified,
                                    None,
                                    None,
                                    &[],
                                    ms,
                                )?;
                            }
                        }
                    }
                    Err(_) => {
                        log_base_sync(ctx.state_dir, "failed", certified, None, None, &[], 0)?;
                    }
                }
            }
        }
        if resolution_tier != Some(Tier::Edited)
            && let Some((message, next)) = ready_refusal(
                ctx.state_dir,
                pr.number,
                pr.draft,
                &ids,
                &checks,
                on_base,
                settings.pull_request_draft,
            )
        {
            return Ok(not_ready(message, next));
        }
        // Retroactive mode: the personal setting or the owner's answer in planning says whether
        // the run keeps the description that the branch's authors wrote (contract §6,
        // "`pull-request`: an earlier description"). This step never asks.
        let kept = keeps_description(
            &state,
            ctx.answers,
            settings.pull_request_description,
            ctx.eval.is_some(),
        );
        if pr.body.trim().is_empty() {
            return Ok(not_ready(
                "The pull request description is empty.",
                format!(
                    "{describe} `gh pr edit {} --body-file {body_file}`, then call done.",
                    pr.number
                ),
            ));
        }
        let base_config = run_base_config(ctx.top, ctx.state_dir, &state)?;
        let tokens = configured_skip_tokens(ctx, base_config.as_ref())?;
        let fields = match (
            has_skip_marker(&pr.title, &tokens),
            has_skip_marker(&pr.body, &tokens),
        ) {
            (true, false) => Some(("title contains", "--title …")),
            (false, true) => Some(("description contains", "--body …")),
            (true, true) => Some(("title and description contain", "--title … --body …")),
            (false, false) => None,
        };
        if let Some((fields, flags)) = fields {
            return Ok(not_ready(
                format!("The pull request {fields} a skip-CI marker."),
                format!(
                    "Ask the owner first if the owner wrote the affected text. Remove the marker and describe it in words instead. Run `gh pr edit {} {flags}` with the edited text inline, then call done.",
                    pr.number
                ),
            ));
        }
        if let Some(pattern) = guide::title_pattern(base_config.as_ref())?
            && !regex::Regex::new(&pattern).is_ok_and(|title| title.is_match(&pr.title))
        {
            return Ok(not_ready(
                format!(
                    "The pull request title does not match the repository's pullRequest.titlePattern `{pattern}`."
                ),
                format!(
                    "Run `gh pr edit {} --title \"…\"` with a title that matches the pattern, then call done.",
                    pr.number
                ),
            ));
        }
        let facts = guide::Facts::read(ctx.top, ctx.state_dir, ctx.run);
        let report = body::check(&pr.body, &facts.rules());
        if !kept && !report.refusals.is_empty() {
            return Ok(not_ready(
                format!(
                    "The pull request description breaks these rules: {}",
                    body::list(&report.refusals)
                ),
                format!(
                    "Ask the owner first if the owner wrote the description. {describe} `gh pr edit {} --body-file {body_file}`, then call done.",
                    pr.number
                ),
            ));
        }
        // ADLC owns the footer block at the end of the description. It replaces only that
        // block, and never asks, also when the run keeps the authors' text (contract §6,
        // "`pull-request`: the footer block").
        let report = artifacts::published_url(ctx.state_dir, run_report::NAME, certified);
        let refused = artifacts::refused_names(ctx.state_dir, certified);
        let with_footer = |author: &str| {
            guide::body_with_footer(
                ctx.top,
                ctx.state_dir,
                ctx.run,
                Some(certified),
                author,
                kept,
                &checks,
                report.as_deref(),
                &refused,
            )
        };
        let wanted = match with_footer(&pr.body) {
            Ok(body) => body,
            Err(refusal) => return Ok(Outcome::Refused(refusal)),
        };
        if !follow_ups::same_body(&wanted, &pr.body) {
            // Two host calls can take 30 s each, and 30 s remain to answer.
            let needs_time = Duration::from_secs(90);
            let refuse = |body: &str| -> Result<Outcome, Refusal> {
                let file = ctx.state_dir.join(guide::BODY_FILE);
                std::fs::write(&file, body)
                    .map_err(|_| host_error("Make the run folder writable, then call done."))?;
                Ok(not_ready(
                    "The pull request description does not end with ADLC's current footer block.",
                    format!(
                        "ADLC wrote the description with its footer block to `{body_file}`. It changed only the footer block. Run `gh pr edit {} --body-file {body_file}`, then call done.",
                        pr.number
                    ),
                ))
            };
            let low_time =
                || crate::timing::reply_time_left().is_some_and(|left| left < needs_time);
            if low_time() {
                return refuse(&wanted);
            }
            // Read the description again so an edit that the author made since the lookup
            // stays. The host edit has no precondition, so a later edit can still lose the race.
            match host.description(pr.number) {
                Ok(fresh) => {
                    let fresh_wanted = match with_footer(&fresh) {
                        Ok(body) => body,
                        Err(refusal) => return Ok(Outcome::Refused(refusal)),
                    };
                    if !follow_ups::same_body(&fresh_wanted, &fresh) {
                        if low_time() {
                            return refuse(&fresh_wanted);
                        }
                        if host.set_description(pr.number, &fresh_wanted).is_err() {
                            return refuse(&fresh_wanted);
                        }
                    }
                }
                Err(_) => return refuse(&wanted),
            }
        }
        // The comment comes from the run base only, so the branch cannot choose what the
        // owner's token posts.
        if let screenshots::Screenshot::Comment(comment) =
            screenshots::Screenshot::read(ctx.top, ctx.state_dir, ctx.run, base_config.as_ref())?
        {
            let posted = host.comment_bodies(pr.number).and_then(|bodies| {
                if bodies.iter().any(|body| body.trim() == comment) {
                    return Ok(false);
                }
                host.post_comment(pr.number, &comment).map(|()| true)
            });
            match posted {
                Ok(true) => state::append_log(
                    ctx.state_dir,
                    &json!({"event":"screenshots-comment","number":pr.number}),
                )
                .map_err(|_| host_error("Make log.jsonl writable, then call done."))?,
                Ok(false) => {}
                Err(error) => {
                    let file = ctx.state_dir.join(screenshots::COMMENT_FILE);
                    std::fs::write(&file, &comment)
                        .map_err(|_| host_error("Make the run folder writable, then call done."))?;
                    return Ok(not_ready(
                        format!(
                            "ADLC could not post the screenshot comment on pull request {}: {}",
                            pr.number, error.message
                        ),
                        format!(
                            "Run `gh pr comment {} --body-file {}`, then call done. Do not take the screenshot yourself.",
                            pr.number,
                            crate::path_text::run_path(&file).display()
                        ),
                    ));
                }
            }
        }
        let mut record = json!({"schema":"adlc.pull-request/1","number":pr.number,"url":pr.url,"headRef":pr.head_ref,"headSha":pr.head_sha});
        let old = std::fs::read(ctx.state_dir.join("pull-request.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(|old| {
                old["number"] == pr.number
                    && (old["headSha"] == pr.head_sha || old["headSha"] == pulled_head)
            });
        let recorded = old.is_some();
        // Artifacts: once per certified head, best effort (contract §6, "`pull-request`:
        // artifacts"). A refused publish keeps the page and never blocks the step.
        let earlier = old
            .as_ref()
            .and_then(|old| old["artifacts"].as_array().cloned())
            .filter(|list| list.iter().all(|a| a["status"] == "published"));
        if let Some(list) = earlier {
            record["artifacts"] = json!(list);
        } else {
            let level = artifacts::level(
                ctx.top,
                ctx.state_dir,
                settings.pull_request_artifacts,
                ctx.eval.is_some(),
            )?;
            // The run report goes out on every run but an eval run. The level decides its
            // detail and the other artifacts.
            if ctx.eval.is_none() {
                let mut records = artifacts::publish_all(
                    ctx.top,
                    ctx.state_dir,
                    ctx.run,
                    level,
                    host,
                    (pr.number, &pr.url),
                    certified,
                );
                // The ADLC block now links the report in place of the folded follow-ups.
                // Best effort: a failed write leaves the folded form, which the next `done`
                // asks the agent to replace.
                let link = records
                    .iter()
                    .position(|r| r["name"] == run_report::NAME && r["url"].is_string());
                let refused = artifacts::names_not_published(&records);
                if let Some(at) = link.or_else(|| (!refused.is_empty()).then_some(0)) {
                    let url = link.and_then(|at| records[at]["url"].as_str().map(str::to_owned));
                    let linked = host.description(pr.number).and_then(|body| {
                        let wanted = guide::body_with_footer(
                            ctx.top,
                            ctx.state_dir,
                            ctx.run,
                            Some(certified),
                            &body,
                            kept,
                            &checks,
                            url.as_deref(),
                            &refused,
                        )?;
                        if follow_ups::same_body(&wanted, &body) {
                            return Ok("present");
                        }
                        host.set_description(pr.number, &wanted).map(|()| "written")
                    });
                    match linked {
                        Ok(status) => records[at]["descriptionLink"] = json!(status),
                        Err(error) => {
                            records[at]["descriptionLink"] = json!("failed");
                            records[at]["descriptionReason"] = json!(error.message);
                        }
                    }
                }
                record["artifacts"] = json!(records);
            }
        }
        // The log line comes first: a record on disk always has its log line.
        if !recorded {
            state::append_log(
                ctx.state_dir,
                &json!({"ts":crate::engine::now_millis(),"event":"pull-request","number":pr.number,"url":pr.url}),
            )
            .map_err(|_| host_error("Make log.jsonl writable, then call done."))?;
        }
        std::fs::write(
            ctx.state_dir.join("pull-request.json"),
            format!("{record}\n"),
        )
        .map_err(|_| host_error("Make the run folder writable, then call done."))?;
        // The owner's opt-in comment on the named issue comes after the pull request opens,
        // so it can link to it (contract §6, "`pull-request`: the issue comment").
        let named: Option<crate::state::NamedIssue> =
            serde_json::from_value(state["namedIssue"].clone()).ok();
        if let Some(issue) = issue_comment::applies(
            settings.pull_request_issue_comment,
            ctx.eval.is_some(),
            named.as_ref(),
        ) && !issue_comment::recorded(ctx.state_dir, &pr.url)
        {
            let (message, next) = issue_comment::ask(ctx.state_dir, issue, |issue| {
                crate::named_issue::reread(ctx.top, issue)
            })?;
            return Ok(not_ready(message, next));
        }
        if resolution_tier == Some(Tier::Edited) {
            Ok(Outcome::PullRequestResolution)
        } else {
            Ok(Outcome::Pass)
        }
    }();
    match result {
        Ok(outcome) => outcome,
        Err(error) if error.code == "config" => Outcome::Refused(error),
        Err(error) => not_ready(error.message, error.next),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::ArtifactsLevel;
    use crate::testutil::git;

    #[test]
    fn a_policy_lock_on_hold_leaves_the_step_on_the_personal_value() {
        for (locked, personal) in [(true, false), (false, true)] {
            let repo = crate::testutil::temp_repo("pull-request-hold-lock");
            std::fs::create_dir_all(repo.join(".adlc")).unwrap();
            std::fs::write(
                repo.join(".adlc/config.json"),
                r#"{"policy":".adlc/policy.json"}"#,
            )
            .unwrap();
            std::fs::write(
                repo.join(".adlc/policy.json"),
                serde_json::json!({"lock":{"pullRequest.hold":locked}}).to_string(),
            )
            .unwrap();
            let file = repo.join(".git/personal-settings.json");
            std::fs::write(
                &file,
                serde_json::json!({"pullRequest":{"hold":personal}}).to_string(),
            )
            .unwrap();
            let _settings = crate::settings::test_settings(&file);
            // The listing shows the lock ...
            let listing = crate::settings::list(&repo).unwrap();
            let hold = &listing["settings"][0];
            assert_eq!(hold["key"], "pullRequest.hold");
            assert_eq!(hold["current"], locked, "{listing}");
            assert_eq!(hold["source"], "organisation", "{listing}");
            assert!(hold["lockedBy"].is_object(), "{listing}");
            // ... but the step reads only the personal file.
            let ctx = CheckCtx {
                eval: None,
                top: &repo,
                run: "unused",
                folder: "unused",
                state_dir: &repo.join(".git/no-run"),
                answers: &[],
                on_done: true,
            };
            let outcome = check(&ctx);
            assert_eq!(
                outcome == Outcome::PullRequestHeld,
                personal,
                "lock {locked}, personal {personal}: {outcome:?}"
            );
        }
    }

    fn host(server: &host_fixture::Server) -> GitHubPullRequests {
        GitHubPullRequests(
            GitHub::new(
                server.url.clone(),
                "example/project".into(),
                Secret::new(["synthetic", "read"].join("-")),
            )
            .unwrap(),
        )
    }
    #[test]
    fn fork_pr_with_the_same_branch_does_not_match() {
        let server = host_fixture::Server::new();
        let sha = "a".repeat(40);
        server.open(&sha, "T-0000000000000000000000000A");
        server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"change","sha":sha,"repo":{"full_name":"other/project"}},"state":"open","merged_at":null,"body":"Description"}]));
        assert!(host(&server).for_commit(&sha).unwrap().is_empty());
    }
    #[test]
    fn deleted_fork_entry_is_skipped_and_the_lookup_continues() {
        let server = host_fixture::Server::new();
        let sha = "a".repeat(40);
        server.open(&sha, "T-0000000000000000000000000A");
        server.respond(json!([
            {"number":6,"html_url":"https://github.com/example/project/pull/6","head":{"ref":"change","sha":sha,"repo":null},"state":"closed","merged_at":null,"title":"Old","body":"Description"},
            {"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"change","sha":sha,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"title":"Change","body":"Description"}
        ]));
        let pulls = host(&server).for_commit(&sha).unwrap();
        assert_eq!(pulls.len(), 1);
        assert_eq!(pulls[0].number, 7);
    }
    #[test]
    fn view_urls_show_files_folders_and_plain_markdown() {
        let repo = crate::testutil::temp_repo("view-urls");
        git(
            &repo,
            &["remote", "add", "origin", "https://github.com/acme/app.git"],
        )
        .unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(repo.join("README.md"), "# App\n").unwrap();
        git(&repo, &["add", "--", "src/a.rs", "README.md"]).unwrap();
        git(&repo, &["commit", "--no-gpg-sign", "-m", "Synthetic base"]).unwrap();
        let sha = git(&repo, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        let at = |path: &str| format!("https://github.com/acme/app/{path}");
        let cases = [
            ("src/a.rs", Some(at(&format!("blob/{sha}/src/a.rs")))),
            (
                "README.md",
                Some(at(&format!("blob/{sha}/README.md?plain=1"))),
            ),
            ("src", Some(at(&format!("tree/{sha}/src")))),
            ("src/new.rs", None),
        ];
        for (path, expected) in cases {
            assert_eq!(view_url(&repo, &sha, path), expected, "{path}");
        }
        assert_eq!(view_url(&repo, "not-a-commit", "src/a.rs"), None);
    }

    #[test]
    fn draft_open_pr_passes_and_repository_comparison_ignores_case() {
        let repo = crate::testutil::temp_repo("draft-pull-request");
        git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]).unwrap();
        git(
            &repo,
            &[
                "commit",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "Synthetic base",
            ],
        )
        .unwrap();
        let server = host_fixture::Server::new();
        let sha = git(&repo, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"main","sha":sha,"repo":{"full_name":"EXAMPLE/Project"}},"state":"open","draft":true,"merged_at":null,"title":"Change","body":"Description"}]));
        let dir = repo.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("state.json"), r#"{"branch":"main"}"#).unwrap();
        adlc_packs::changes::record_base(&repo, &dir).unwrap();
        let run = "T-0000000000000000000000000A";
        adlc_evidence::close_run(&adlc_evidence::CloseRun {
            repo: &repo,
            ticket: run,
            branch: Some("main"),
            signals: &[],
            signer: &adlc_evidence::Signer::Unsigned,
            namespace: adlc_evidence::Namespace::Adlc,
        });
        assert_eq!(
            check_with(
                &CheckCtx {
                    eval: None,
                    top: &repo,
                    run,
                    folder: run,
                    state_dir: &dir,
                    answers: &[],
                    on_done: true
                },
                &host(&server),
                &Settings::default()
            ),
            Outcome::Pass
        );
        assert!(server.requests.lock().unwrap()[0].contains("/pulls?per_page=100"));
    }
    #[test]
    fn api_commit_requires_full_lowercase_hex_before_lookup() {
        let server = host_fixture::Server::new();
        for sha in [
            "a".repeat(39),
            "A".repeat(40),
            "g".repeat(64),
            "../other".into(),
        ] {
            assert!(host(&server).for_commit(&sha).is_err(), "{sha}");
        }
        assert!(server.requests.lock().unwrap().is_empty());
        for sha in ["a".repeat(40), "b".repeat(64)] {
            assert!(host(&server).for_commit(&sha).is_ok());
        }
    }

    fn with_pull(base_config: &str, working_config: &str, title: &str, body: &str) -> Outcome {
        with_pull_base(Some(base_config), working_config, title, body)
    }

    fn with_pull_base(
        base_config: Option<&str>,
        working_config: &str,
        title: &str,
        body: &str,
    ) -> Outcome {
        let pull = PullRun::new(base_config, working_config, title, body);
        pull.check()
    }

    struct PullRun {
        repo: crate::testutil::Scratch,
        dir: std::path::PathBuf,
        server: host_fixture::Server,
    }

    impl PullRun {
        const RUN: &str = "T-0000000000000000000000000A";

        fn check(&self) -> Outcome {
            self.check_answered(&[])
        }

        fn check_answered(&self, answers: &[crate::state::Answer]) -> Outcome {
            self.check_with_settings(answers, &Settings::default())
        }

        fn check_with_settings(
            &self,
            answers: &[crate::state::Answer],
            settings: &Settings,
        ) -> Outcome {
            check_with(
                &CheckCtx {
                    eval: None,
                    top: &self.repo,
                    run: Self::RUN,
                    folder: Self::RUN,
                    state_dir: &self.dir,
                    answers,
                    on_done: true,
                },
                &host(&self.server),
                settings,
            )
        }

        fn new(base_config: Option<&str>, working_config: &str, title: &str, body: &str) -> Self {
            let repo = crate::testutil::temp_repo("pr-text");
            git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]).unwrap();
            std::fs::create_dir_all(repo.join(".adlc")).unwrap();
            let config_path = repo.join(".adlc/config.json");
            std::fs::write(
                &config_path,
                base_config.unwrap_or(r#"{"pullRequest":{"skipTokens":["[base marker]"]}}"#),
            )
            .unwrap();
            git(&repo, &["add", "--", ".adlc/config.json"]).unwrap();
            git(&repo, &["commit", "--no-gpg-sign", "-m", "Synthetic base"]).unwrap();
            let dir = repo.join(".git/run");
            std::fs::create_dir_all(&dir).unwrap();
            if base_config.is_some() {
                adlc_packs::changes::record_base(&repo, &dir).unwrap();
            }
            std::fs::write(&config_path, working_config).unwrap();
            std::fs::write(dir.join("state.json"), r#"{"branch":"main"}"#).unwrap();
            let sha = read_git(&repo, &["rev-parse", "HEAD"]).unwrap();
            adlc_evidence::close_run(&adlc_evidence::CloseRun {
                repo: &repo,
                ticket: Self::RUN,
                branch: Some("main"),
                signals: &[],
                signer: &adlc_evidence::Signer::Unsigned,
                namespace: adlc_evidence::Namespace::Adlc,
            });
            let server = host_fixture::Server::new();
            server.respond(json!([{"number":7,"html_url":"https://github.com/example/project/pull/7","head":{"ref":"main","sha":sha,"repo":{"full_name":"example/project"}},"state":"open","merged_at":null,"title":title,"body":body}]));
            Self { repo, dir, server }
        }
    }

    fn refuses_without_echoing(outcome: Outcome, marker: &str, title: bool, body: bool) {
        let Outcome::NotReady { message, next } = outcome else {
            panic!("expected a refusal for {marker}, got {outcome:?}");
        };
        assert!(message.contains("skip-CI marker"), "{message}");
        assert!(next.contains("describe it in words"), "{next}");
        assert!(
            next.contains("Ask the owner first") && next.contains("if the owner wrote"),
            "{next}"
        );
        let options = match (title, body) {
            (true, false) => "--title …",
            (false, true) => "--body …",
            (true, true) => "--title … --body …",
            _ => unreachable!(),
        };
        assert_eq!(message.contains("title"), title, "{message}");
        assert_eq!(message.contains("description"), body, "{message}");
        assert!(
            next.contains(&format!("`gh pr edit 7 {options}`")),
            "{next}"
        );
        for text in [message, next] {
            assert!(!text.to_ascii_lowercase().contains(marker), "{text}");
        }
    }

    #[test]
    fn refuses_raw_ci_skip_markers_in_title_or_description() {
        for (title, body, marker) in [
            ("Update [SKIP\t  CI]", "Synthetic change", "[skip ci]"),
            ("Update", "`[ci skip]`", "[ci skip]"),
            ("Update", "```\n[no ci]\n```", "[no ci]"),
            ("Update", "<!-- [skip actions] -->", "[skip actions]"),
            (
                "Update",
                "<details>\n[actions skip]\n</details>",
                "[actions skip]",
            ),
            ("Update", "***no_ci***", "***no_ci***"),
            (
                "Update",
                "Notes\n  SKIP-CHECKS: \t true\n",
                "skip-checks: true",
            ),
            ("Update", "Notes\nskip-checks:true", "skip-checks:true"),
            ("Update", "[skip\n  ci]", "[skip ci]"),
        ] {
            refuses_without_echoing(
                with_pull("{}", "{}", title, body),
                marker,
                title != "Update",
                title == "Update",
            );
        }
        refuses_without_echoing(
            with_pull("{}", "{}", "[skip ci]", "[skip ci]"),
            "[skip ci]",
            true,
            true,
        );
        assert_eq!(
            with_pull(
                "{}",
                "{}",
                "Update",
                "Use the skip-CI marker in words; skip-checks:true is not a line."
            ),
            Outcome::Pass
        );
    }

    #[test]
    fn unions_skip_markers_from_base_and_working_config() {
        let base = r#"{"pullRequest":{"skipTokens":["[omit  rollout]"]}}"#;
        let working = r#"{"pullRequest":{"skipTokens":["[omit publish]"]}}"#;
        for marker in ["[omit rollout]", "[omit publish]"] {
            refuses_without_echoing(
                with_pull(base, working, "Update", &marker.to_ascii_uppercase()),
                marker,
                false,
                true,
            );
        }
    }

    #[test]
    fn invalid_pull_request_config_names_the_key_and_fix() {
        for (value, key) in [
            (json!({"skipToken":[]}), "pullRequest.skipToken"),
            (json!({"skipTokens":true}), "pullRequest.skipTokens"),
            (json!({"skipTokens":["ab"]}), "pullRequest.skipTokens"),
            (json!({"skipTokens":["   "]}), "pullRequest.skipTokens"),
            (json!({"skipTokens":[" x "]}), "pullRequest.skipTokens"),
            (
                json!({"skipTokens":["x".repeat(65)]}),
                "pullRequest.skipTokens",
            ),
            (json!({"skipTokens":["one\ntwo"]}), "pullRequest.skipTokens"),
            (json!({"skipTokens":["one\ttwo"]}), "pullRequest.skipTokens"),
            (
                json!({"skipTokens":["[omit work]", "[OMIT  WORK]"]}),
                "pullRequest.skipTokens",
            ),
            (
                json!({"skipTokens":(0..21).map(|n| format!("[omit {n}]")).collect::<Vec<_>>()}),
                "pullRequest.skipTokens",
            ),
            (json!([]), "pullRequest"),
        ] {
            let invalid = json!({"pullRequest":value}).to_string();
            for (base, working) in [("{}", invalid.as_str()), (&invalid, "{}")] {
                let outcome = with_pull(base, working, "Update", "Synthetic change");
                assert!(
                    matches!(outcome, Outcome::Refused(ref refusal)
                        if refusal.code == "config" && refusal.message.contains(key)
                            && refusal.message.to_ascii_lowercase().contains("remove it")
                            && refusal.next.contains("Fix .adlc/config.json")),
                    "{outcome:?}"
                );
            }
        }
    }

    #[test]
    fn no_recorded_base_checks_working_tree_only() {
        let working = r#"{"pullRequest":{"skipTokens":["[work marker]"]}}"#;
        assert_eq!(
            with_pull_base(None, working, "Update", "[base marker]"),
            Outcome::Pass
        );
        refuses_without_echoing(
            with_pull_base(None, working, "Update", "[work marker]"),
            "[work marker]",
            false,
            true,
        );
    }

    #[test]
    fn trims_skip_tokens_before_matching_and_measuring() {
        let config = r#"{"pullRequest":{"skipTokens":["[x] "]}}"#;
        refuses_without_echoing(
            with_pull("{}", config, "[x]", "Normal text"),
            "[x]",
            true,
            false,
        );
        let padded =
            json!({"pullRequest":{"skipTokens":[format!("[x]{}", " ".repeat(64))]}}).to_string();
        assert_eq!(
            with_pull("{}", &padded, "Update", "Normal text"),
            Outcome::Pass
        );
    }

    #[test]
    fn instruction_names_the_unfixed_review_findings_that_the_core_adds() {
        let dir = crate::testutil::temp_dir("pull-request-findings");
        assert_eq!(
            instruction(&dir, "Open it.".into(), false, &[], &[], false),
            "Open it."
        );
        // An Appendix check that changed after the plan approval keeps the pull request a draft.
        let checks = [HeldCheck {
            line: "Check 1 changed after the owner approved the plan.".into(),
            key: "check 1: a".into(),
        }];
        assert_eq!(
            instruction(
                &dir,
                "Run `gh pr create --head x`.".into(),
                false,
                &[],
                &checks,
                false,
            ),
            "Run `gh pr create --draft --head x`. ADLC lists the Appendix checks that changed after the plan approval in the description, in the section \"ADLC: needs your decision\". Do not write that section or list the checks yourself. The length rules skip it. Keep the pull request a draft, whatever the owner's pullRequest.draft setting: the run leaves Appendix checks that changed after the plan approval for the owner to decide. Never run `gh pr ready`; the owner marks it ready."
        );
        crate::review_findings::tests::write_state(
            &dir,
            "review",
            &[
                ("R1", "follow-up", "low", "Name the case.", None),
                (
                    "R2",
                    "disputed",
                    "high",
                    "Overflow.",
                    Some("The value is capped."),
                ),
            ],
        );
        assert_eq!(
            instruction(&dir, "Open it.".into(), false, &[], &[], false),
            "Open it. ADLC adds the review findings that the run did not fix (R1) to the description, in the section \"ADLC\". Do not write those sections or list the findings yourself. The length rules skip them."
        );
        // A design change for the owner keeps the pull request a draft, whatever the setting.
        crate::review_findings::tests::write_state(
            &dir,
            "review",
            &[(
                "R1",
                "not-fixed",
                "high",
                "Times out.",
                Some("design-change: In the request."),
            )],
        );
        assert_eq!(
            instruction(
                &dir,
                "Run `gh pr create --head x`.".into(),
                false,
                &[],
                &[],
                false
            ),
            "Run `gh pr create --draft --head x`. ADLC adds the review findings that the run did not fix (R1) to the description, in the sections \"ADLC: needs your decision\" and \"ADLC\". Do not write those sections or list the findings yourself. The length rules skip them. Keep the pull request a draft, whatever the owner's pullRequest.draft setting: the run leaves design changes (R1) for the owner to decide. Never run `gh pr ready`; the owner marks it ready."
        );
        // The owner kept the design change as built: the pull request was ready at the last
        // feedback round, which knew R1. The instruction leaves the draft state alone, also for
        // the early draft and whatever the setting.
        std::fs::write(
            dir.join(crate::reopen::ROUND_FILE),
            json!({"schema": crate::reopen::ROUND_SCHEMA, "round": 1, "items": [],
                "draftAtReopen": false, "decisionsAtReopen": ["R1"]})
            .to_string(),
        )
        .unwrap();
        let kept = " Do not change the draft state of the pull request: the owner marked it ready to keep the design changes (R1) as built.";
        let text = instruction(
            &dir,
            "Run `gh pr create --head x`.".into(),
            true,
            &[],
            &[],
            false,
        );
        assert!(text.starts_with("Run `gh pr create --head x`."), "{text}");
        assert!(text.ends_with(kept), "{text}");
        std::fs::write(
            dir.join("early-draft.json"),
            json!({"schema": "adlc.early-draft/1",
                "pull": {"number": 7, "url": "https://example.test/pull/7", "author": "writer"}})
            .to_string(),
        )
        .unwrap();
        for setting in [true, false] {
            let text = instruction(&dir, "Open it.".into(), setting, &[], &[], false);
            assert!(text.contains("--body-file <body file>`. Never"), "{text}");
            assert!(text.ends_with(kept), "{text}");
        }
        // A failed step whose tests fail the same way on the run base always holds the draft:
        // the owner cannot keep it as built, also when a feedback round knew the design change.
        // Each row: the failure, whether the pull request is a draft, whether done refuses it.
        let ids = ["R1".to_string()];
        for (on_base, draft, refused) in [
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            let text = instruction(&dir, "Open it.".into(), false, &[], &[], on_base);
            assert_eq!(
                text.contains("Leave it as a draft")
                    && text.contains("a failed step whose tests fail the same way on the run base")
                    && !text.contains(kept),
                on_base,
                "{text}"
            );
            let refusal = ready_refusal(&dir, 7, draft, &ids, &[], on_base, false);
            assert_eq!(refusal.is_some(), refused, "{on_base} {draft}: {refusal:?}");
            if let Some((message, next)) = refusal {
                assert!(
                    message.contains("fail the same way on the run base"),
                    "{message}"
                );
                assert_eq!(
                    next,
                    "Run `gh pr ready 7 --undo` to keep it a draft, then call done."
                );
            }
        }
        // A check that ADLC could not compare still holds the draft, but the instruction
        // gives its reason and a next action, and never says that the checks changed after the
        // plan approval.
        let failed_dir = crate::testutil::temp_dir("pull-request-compare-failed");
        let failed = HeldCheck {
            line: "ADLC could not compare the Appendix checks with the approved plan. The reason: Cannot read spec.md at the approved plan commit dddd: git cannot find it.".into(),
            key: crate::build_steps::COMPARE_FAILED_KEY.into(),
        };
        let text = instruction(
            &failed_dir,
            "Run `gh pr create --head x`.".into(),
            false,
            &[],
            std::slice::from_ref(&failed),
            false,
        );
        assert!(
            text.starts_with("Run `gh pr create --draft --head x`."),
            "{text}"
        );
        assert!(
            text.contains("ADLC could not compare the Appendix checks with the approved plan. The reason: Cannot read spec.md at the approved plan commit dddd: git cannot find it."),
            "{text}"
        );
        assert!(
            text.contains("`next`") && text.contains("restore the named state"),
            "{text}"
        );
        assert!(!text.contains("changed after the plan approval"), "{text}");
        let (message, next) = ready_refusal(
            &failed_dir,
            7,
            false,
            &[],
            std::slice::from_ref(&failed),
            false,
            false,
        )
        .unwrap();
        assert!(
            message.contains("could not compare the Appendix checks with the approved plan")
                && message.contains(
                    "Cannot read spec.md at the approved plan commit dddd: git cannot find it."
                )
                && message.contains("`next`")
                && message.contains("restore the named state")
                && !message.contains("changed after the plan approval"),
            "{message}"
        );
        assert_eq!(
            next,
            "Run `gh pr ready 7 --undo` to keep it a draft, then call done."
        );
    }

    #[test]
    fn instruction_lists_explained_survivors_for_the_description() {
        let dir = crate::testutil::temp_dir("pull-request-explained");
        std::fs::create_dir_all(dir.join("mutation")).unwrap();
        std::fs::write(
            dir.join("mutation/explained.json"),
            json!([{"mutant":"m1","path":"src/a.rs","line":4,"original":"<","replacement":"<=","reason":"The bound is never equal."}]).to_string(),
        )
        .unwrap();
        assert_eq!(
            instruction(&dir, "Open it.".into(), false, &[], &[], false),
            "Open it. In the description, add a section that lists each of these surviving mutants, which the run explained and did not kill with a test: 1. `src/a.rs:4` (`<` to `<=`): The bound is never equal."
        );
    }

    #[test]
    fn the_instruction_ends_with_the_repository_title_rule_then_the_owner_rule() {
        let owner = Settings {
            pull_request_title_rule: "Start with a verb".into(),
            ..Settings::default()
        };
        let template = Settings {
            pull_request_title_rule: "{type}({scope}): {title-50} {emoji}".into(),
            ..Settings::default()
        };
        let placeholder_line = "\nTitle rule: {type}({scope}): {title-50} {emoji}. Fill the placeholders best effort: {type} is the commit type, such as feat or fix; {scope} is the commit scope, such as dashboard; {emoji} is one emoji that fits the change, picked once per run and reused in the title and every commit, never a negative or hostile emoji; {ticket-id} is the ticket id, such as REB-1234; {title-N} is a short title of at most N characters.";
        let rows: &[(&str, &str, &Settings, &str)] = &[
            (
                "both rules",
                r#"{"pullRequest":{"titleRule":"Name the area"}}"#,
                &owner,
                "\nRepository title rule: Name the area\nTitle rule: Start with a verb",
            ),
            (
                "repository rule only",
                r#"{"pullRequest":{"titleRule":"Name the area"}}"#,
                &Settings::default(),
                "\nRepository title rule: Name the area",
            ),
            (
                "owner rule only",
                "{}",
                &owner,
                "\nTitle rule: Start with a verb",
            ),
            ("owner template only", "{}", &template, placeholder_line),
        ];
        for (name, config, settings, end) in rows {
            let pull = PullRun::new(Some(config), "{}", "fix: x", "Body");
            let text = tail(&pull.repo, &pull.dir, PullRun::RUN, settings, None).unwrap();
            assert!(text.ends_with(end), "{name}: {text}");
            assert_eq!(
                text.matches("title rule:").count(),
                end.matches("title rule:").count(),
                "{name}: {text}"
            );
        }
    }

    #[test]
    fn the_open_pull_request_meets_the_description_rules_and_the_title_pattern() {
        let pattern = r#"{"pullRequest":{"titlePattern":"^(feat|fix)(\\([a-z]+\\))?: [a-z]"}}"#;
        let long = format!("{}.\n\nShort.", "word ".repeat(200));
        for (name, base, title, body, refused) in [
            // A long first paragraph is a length notice, not a refusal.
            ("long lead", "{}", "Update", long.as_str(), None),
            (
                "list lead",
                "{}",
                "Update",
                "- A list first.",
                Some("`lead`"),
            ),
            (
                "relative link",
                "{}",
                "Update",
                "See [it](docs/a.md).",
                Some("`relative-link`"),
            ),
            (
                "title matches",
                pattern,
                "fix(core): keep drafts",
                "Synthetic change",
                None,
            ),
            (
                "title breaks the pattern",
                pattern,
                "Keep drafts",
                "Synthetic change",
                Some("titlePattern"),
            ),
        ] {
            let outcome = with_pull(base, "{}", title, body);
            match refused {
                None => assert_eq!(outcome, Outcome::Pass, "{name}"),
                Some(rule) => {
                    let Outcome::NotReady { message, next } = &outcome else {
                        panic!("{name}: {outcome:?}");
                    };
                    assert!(message.contains(rule), "{name}: {message}");
                    assert!(next.contains("gh pr edit 7"), "{name}: {next}");
                }
            }
        }
        // The footer block: ADLC writes a stale footer in the same call from a fresh read,
        // and falls back to the body file and today's refusal when it cannot.
        const PULL: &str = "GET /repos/example/project/pulls/7";
        const EDIT: &str = "PATCH /repos/example/project/pulls/7";
        struct FooterCase {
            name: &'static str,
            old: &'static str,
            fresh: Option<&'static str>,
            edit: u16,
            reply_secs: Option<u64>,
            attempts: usize,
            written: bool,
            author: &'static str,
        }
        let footer_cases = [
            FooterCase {
                name: "stale footer is fixed in the same call",
                old: "Synthetic change R1",
                fresh: Some("Synthetic change R1"),
                edit: 200,
                reply_secs: Some(600),
                attempts: 1,
                written: true,
                author: "Synthetic change R1",
            },
            FooterCase {
                name: "author edit before the fresh read stays",
                old: "Old text R1",
                fresh: Some("Old text R1\n\nAn edit by the author."),
                edit: 200,
                reply_secs: Some(600),
                attempts: 1,
                written: true,
                author: "Old text R1\n\nAn edit by the author.",
            },
            FooterCase {
                name: "CRLF author text stays under the comparison",
                old: "Old text R1\r\n",
                fresh: Some("Old text R1\r\n\r\nAn edit by the author.\r\n"),
                edit: 200,
                reply_secs: Some(600),
                attempts: 1,
                written: true,
                author: "Old text R1\r\n\r\nAn edit by the author.\r\n",
            },
            FooterCase {
                name: "failed write falls back to the body file",
                old: "Synthetic change R1",
                fresh: Some("Synthetic change R1"),
                edit: 422,
                reply_secs: Some(600),
                attempts: 1,
                written: false,
                author: "Synthetic change R1",
            },
            FooterCase {
                name: "failed read falls back to the body file",
                old: "Synthetic change R1",
                fresh: None,
                edit: 200,
                reply_secs: Some(600),
                attempts: 0,
                written: false,
                author: "Synthetic change R1",
            },
            FooterCase {
                name: "too little reply time falls back to the body file",
                old: "Synthetic change R1",
                fresh: Some("An ignored edit R1"),
                edit: 200,
                reply_secs: Some(30),
                attempts: 0,
                written: false,
                author: "Synthetic change R1",
            },
        ];
        for FooterCase {
            name,
            old,
            fresh,
            edit,
            reply_secs,
            attempts,
            written,
            author,
        } in footer_cases
        {
            let pull = PullRun::new(Some("{}"), "{}", "Update", old);
            let sha = read_git(&pull.repo, &["rev-parse", "HEAD"]).unwrap();
            std::fs::write(
                pull.dir.join("pull-request.json"),
                json!({
                    "schema": "adlc.pull-request/1", "number": 7,
                    "url": "https://github.com/example/project/pull/7",
                    "headRef": "main", "headSha": sha, "artifacts": []
                })
                .to_string(),
            )
            .unwrap();
            crate::review_findings::tests::write_state(
                &pull.dir,
                "review",
                &[("R1", "follow-up", "low", "Name the case.", None)],
            );
            match fresh {
                Some(body) => pull.server.respond_path(PULL, 200, json!({"body": body})),
                None => pull.server.respond_path(PULL, 500, json!({})),
            }
            pull.server.respond_path(EDIT, edit, json!({}));
            let deadline = reply_secs
                .map(|secs| adlc_base::clock::now() + std::time::Duration::from_secs(secs));
            let outcome = crate::timing::with_reply_deadline(deadline, || pull.check());
            let patches: Vec<String> = pull
                .server
                .bodies
                .lock()
                .unwrap()
                .iter()
                .filter(|body| {
                    body.as_object()
                        .is_some_and(|object| object.len() == 1 && object.contains_key("body"))
                })
                .map(|body| body["body"].as_str().unwrap().to_owned())
                .collect();
            let body_file = pull.dir.join(guide::BODY_FILE);
            assert_eq!(patches.len(), attempts, "{name}: {patches:?}");
            if written {
                assert_eq!(outcome, Outcome::Pass, "{name}");
                assert!(
                    follow_ups::same_body(&follow_ups::strip(&patches[0]), author),
                    "{name}: {}",
                    patches[0]
                );
                assert!(patches[0].contains(follow_ups::FOOTER_START), "{name}");
                assert!(!body_file.exists(), "{name}");
            } else {
                if attempts == 1 {
                    assert!(
                        follow_ups::same_body(&follow_ups::strip(&patches[0]), author),
                        "{name}: {}",
                        patches[0]
                    );
                }
                let Outcome::NotReady { message, next } = &outcome else {
                    panic!("{name}: {outcome:?}");
                };
                assert_eq!(
                    message,
                    "The pull request description does not end with ADLC's current footer block.",
                    "{name}"
                );
                assert!(
                    next.contains("ADLC wrote the description with its footer block to")
                        && next.contains("It changed only the footer block.")
                        && next.contains("Run `gh pr edit 7 --body-file")
                        && next.ends_with("then call done."),
                    "{name}: {next}"
                );
                let saved = std::fs::read_to_string(&body_file).unwrap();
                assert!(
                    follow_ups::same_body(&follow_ups::strip(&saved), author),
                    "{name}: {saved}"
                );
                assert!(saved.contains(follow_ups::FOOTER_START), "{name}");
                if name.starts_with("too little reply time") {
                    assert!(
                        !pull
                            .server
                            .requests
                            .lock()
                            .unwrap()
                            .iter()
                            .any(|line| line.starts_with(PULL)),
                        "{name}"
                    );
                }
            }
        }
        let invalid = r#"{"pullRequest":{"titlePattern":"(unclosed"}}"#;
        assert!(
            matches!(with_pull(invalid, "{}", "Update", "Synthetic change"),
                Outcome::Refused(ref refusal) if refusal.code == "config"
                    && refusal.message.contains("pullRequest.titlePattern")),
        );
    }

    #[test]
    fn an_earlier_pull_request_keeps_its_description_unless_the_setting_or_an_answer_updates_it() {
        use DescriptionChoice::{Keep, Update};
        let answer = |text: &str| crate::state::Answer {
            question: DESCRIPTION_QUESTION.into(),
            text: text.into(),
            reply: None,
            by: crate::state::AnswerBy::Owner,
            at: 1,
        };
        // A list lead breaks the `lead` rule of the description check, which only an update
        // applies. The step never asks.
        for (name, setting, answers, expected) in [
            ("no setting, no answer", None, vec![], "pass"),
            ("answer keep", None, vec![answer("keep")], "pass"),
            ("answer update", None, vec![answer("update")], "refuse"),
            ("setting keep", Some(Keep), vec![], "pass"),
            ("setting update", Some(Update), vec![], "refuse"),
            (
                "the setting wins",
                Some(Update),
                vec![answer("keep")],
                "refuse",
            ),
        ] {
            let pull = PullRun::new(None, "{}", "Update", "- A list first.");
            std::fs::write(
                pull.dir.join("state.json"),
                json!({"branch":"main","answers":answers,"retroactive":{"owner":{"kind":"runner","pullRequest":{"number":7}}}}).to_string(),
            )
            .unwrap();
            let settings = Settings {
                pull_request_description: setting,
                ..Settings::default()
            };
            let outcome = pull.check_with_settings(&answers, &settings);
            let got = match &outcome {
                Outcome::Pass => "pass",
                Outcome::NotReady { .. } => "refuse",
                other => panic!("{name}: {other:?}"),
            };
            assert_eq!(got, expected, "{name}: {outcome:?}");
            // The instruction reads the personal settings file, which tests leave unset.
            if setting.is_none() {
                let text = instruction(
                    &pull.dir,
                    "Write the description.".into(),
                    false,
                    &[],
                    &[],
                    false,
                );
                assert_eq!(
                    text == KEPT_DESCRIPTION,
                    expected == "pass",
                    "{name}: {text}"
                );
            }
        }

        let author = "Authors wrote this description.\n\n---\n\nThey kept this paragraph.";
        let previous = follow_ups::apply(
            author,
            "## ADLC follow-ups\n\n- **R1** (low) Earlier excerpt.\n",
        );
        let long = "Finding detail. ".repeat(5000);
        for (name, setting, severity, fits) in [
            ("drop low text in a kept description", Keep, "low", true),
            (
                "drop low text in a run-written description",
                Update,
                "low",
                true,
            ),
            (
                "do not write high overflow in a kept description",
                Keep,
                "high",
                false,
            ),
            (
                "do not write high overflow in a run-written description",
                Update,
                "high",
                false,
            ),
        ] {
            let pull = PullRun::new(None, "{}", "Update", &previous);
            std::fs::write(
                pull.dir.join("state.json"),
                json!({"branch":"main","retroactive":{"owner":{"kind":"runner","pullRequest":{"number":7}}}}).to_string(),
            ).unwrap();
            crate::review_findings::tests::write_state(
                &pull.dir,
                "review",
                &[("R1", "follow-up", severity, &long, Some(&long))],
            );
            let file = pull.dir.join(guide::BODY_FILE);
            std::fs::write(&file, &previous).unwrap();
            let result = pull.check_with_settings(
                &[],
                &Settings {
                    pull_request_description: Some(setting),
                    ..Settings::default()
                },
            );
            let saved = std::fs::read_to_string(&file).unwrap();
            if fits {
                assert!(
                    matches!(result, Outcome::NotReady { next, .. } if next.contains("gh pr edit")),
                    "{name}"
                );
                assert!(saved.len() <= guide::MAX_DESCRIPTION_BYTES, "{name}");
                assert_eq!(follow_ups::strip(&saved).trim_end(), author, "{name}");
                assert!(
                    saved.contains("- **R1** (🟡 low): ") && !saved.contains("Finding detail"),
                    "{name}"
                );
                assert!(
                    body::check(
                        &saved,
                        &guide::Facts::read(&pull.repo, &pull.dir, PullRun::RUN).rules()
                    )
                    .refusals
                    .is_empty(),
                    "{name}"
                );
            } else {
                let Outcome::Refused(refusal) = result else {
                    panic!("{name}: {result:?}")
                };
                assert!(
                    refusal.message.contains("`description-size`")
                        && refusal.message.contains("footer alone"),
                    "{name}: {refusal:?}"
                );
                assert!(!refusal.next.contains("gh pr edit"), "{name}");
                assert_eq!(saved, previous, "{name}");
            }
        }
    }

    #[test]
    fn the_issue_comment_waits_for_the_list_only_when_the_owner_turned_it_on() {
        let pull = PullRun::new(None, "{}", "Update", "Synthetic change");
        std::fs::write(
            pull.dir.join("state.json"),
            r#"{"branch":"main","namedIssue":{"ref":"ABC-123","url":null,"read":false,"linear":true}}"#,
        )
        .unwrap();
        let check = |settings: &Settings| {
            check_with(
                &CheckCtx {
                    eval: None,
                    top: &pull.repo,
                    run: PullRun::RUN,
                    folder: PullRun::RUN,
                    state_dir: &pull.dir,
                    answers: &[],
                    on_done: true,
                },
                &host(&pull.server),
                settings,
            )
        };
        assert_eq!(check(&Settings::default()), Outcome::Pass);
        let on = Settings {
            pull_request_issue_comment: true,
            ..Settings::default()
        };
        let Outcome::NotReady { message, next } = check(&on) else {
            panic!("expected the issue comment to wait");
        };
        assert!(message.contains("ABC-123"), "{message}");
        assert!(
            next.contains("Linear MCP") && next.contains("never guess"),
            "{next}"
        );
        std::fs::write(
            pull.dir.join(issue_comment::RECORD_FILE),
            r#"{"pullRequest":"https://github.com/example/project/pull/7","action":"none"}"#,
        )
        .unwrap();
        assert_eq!(check(&on), Outcome::Pass);
    }

    #[test]
    fn the_run_report_is_published_once_per_head_and_a_refusal_never_blocks() {
        const PUT: &str = "PUT /repos/example/project/pulls/7/artifacts/ADLC%20run%20report";
        const PULL: &str = "GET /repos/example/project/pulls/7";
        const EDIT: &str = "PATCH /repos/example/project/pulls/7";
        // The report goes out at every level, so each row publishes it. The level decides only
        // its detail. (name, base config, personal, put status, puts, published)
        for (name, base, personal, status, puts, published) in [
            ("off by default", "{}", None, 201, true, true),
            ("GitHub default complex", "{}", None, 201, true, true),
            (
                "GitHub base off",
                r#"{"pullRequest":{"artifacts":"off"}}"#,
                None,
                201,
                true,
                true,
            ),
            (
                "personal every",
                "{}",
                Some(ArtifactsLevel::Every),
                201,
                true,
                true,
            ),
            (
                "repository every",
                r#"{"pullRequest":{"artifacts":"every"}}"#,
                None,
                200,
                true,
                true,
            ),
            (
                "personal off wins",
                r#"{"pullRequest":{"artifacts":"every"}}"#,
                Some(ArtifactsLevel::Off),
                201,
                true,
                true,
            ),
            // Nothing in this run is unusual, so below `every` the report holds no detail.
            (
                "repository complex",
                r#"{"pullRequest":{"artifacts":"complex"}}"#,
                None,
                201,
                true,
                true,
            ),
            (
                "personal most",
                "{}",
                Some(ArtifactsLevel::Most),
                201,
                true,
                true,
            ),
            (
                "preview off",
                "{}",
                Some(ArtifactsLevel::Every),
                404,
                true,
                false,
            ),
        ] {
            let pull = PullRun::new(Some(base), "{}", "Update", "Synthetic change");
            if name.starts_with("GitHub ") {
                git(
                    &pull.repo,
                    &[
                        "remote",
                        "add",
                        "origin",
                        "https://github.com/example/project.git",
                    ],
                )
                .unwrap();
                assert_eq!(
                    artifacts::level(&pull.repo, &pull.dir, personal, false).unwrap(),
                    if name == "GitHub base off" {
                        ArtifactsLevel::Off
                    } else {
                        ArtifactsLevel::Complex
                    }
                );
            }
            pull.server
                .respond_path(PUT, status, json!({"number": 3, "name": "ADLC run report"}));
            // A refused edit of the description never blocks the step either.
            pull.server
                .respond_path(PULL, 200, json!({"body": "Synthetic lead.\n"}));
            pull.server.respond_path(EDIT, 500, json!({}));
            let settings = Settings {
                pull_request_artifacts: personal,
                ..Settings::default()
            };
            let check = || {
                check_with(
                    &CheckCtx {
                        eval: None,
                        top: &pull.repo,
                        run: PullRun::RUN,
                        folder: PullRun::RUN,
                        state_dir: &pull.dir,
                        answers: &[],
                        on_done: true,
                    },
                    &host(&pull.server),
                    &settings,
                )
            };
            assert_eq!(check(), Outcome::Pass, "{name}");
            let put_count = || {
                pull.server
                    .requests
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|line| line.starts_with(PUT))
                    .count()
            };
            assert_eq!(put_count(), usize::from(puts), "{name}");
            let records = artifacts::recorded(&pull.dir);
            assert_eq!(records.len(), usize::from(puts), "{name}");
            if !puts {
                continue;
            }
            let sha = read_git(&pull.repo, &["rev-parse", "HEAD"]).unwrap();
            let body = pull.server.bodies.lock().unwrap()[0].clone();
            assert_eq!(body["type"], "embedded_html", "{name}");
            assert_eq!(body["commit_oid"], sha.as_str(), "{name}");
            assert!(
                body["body"]
                    .as_str()
                    .unwrap()
                    .starts_with("<!doctype html>")
            );
            let record = &records[0];
            // The page stays in the run folder either way.
            assert!(
                pull.dir.join("artifacts/adlc-run-report.html").is_file(),
                "{name}"
            );
            if published {
                assert_eq!(record["status"], "published", "{name}");
                assert_eq!(
                    record["url"],
                    "https://github.com/example/project/pull/7/artifacts/3"
                );
                assert_eq!(record["descriptionLink"], "failed", "{name}");
                assert!(
                    record["descriptionReason"]
                        .as_str()
                        .is_some_and(|reason| reason.contains("500")),
                    "{name}: {record}"
                );
            } else {
                assert_eq!(record["status"], "saved", "{name}");
                assert!(
                    record["command"]
                        .as_str()
                        .unwrap()
                        .starts_with("gh pr-artifact publish https://github.com/example/project/pull/7 --name 'ADLC run report'"),
                    "{name}: {record}"
                );
            }
            // A second done on the same head publishes again only after a refusal. After a
            // publish whose description edit was refused, it asks for the linked ADLC block.
            match check() {
                Outcome::NotReady { message, .. } if published => assert!(
                    message.contains("current footer block"),
                    "{name}: {message}"
                ),
                outcome => assert_eq!(outcome, Outcome::Pass, "{name}"),
            }
            assert_eq!(put_count(), if published { 1 } else { 2 }, "{name}");
        }

        // A published tour or visual diff gets one link line in the description, after the
        // lead. The run report has none: the ADLC block links it.
        const REPORT: &str =
            "- 🗺️ [Visual code tour](https://github.com/example/project/pull/7/artifacts/3).";
        const OLD: &str =
            "- 🗺️ [Visual code tour](https://github.com/example/project/pull/7/artifacts/2).";
        const TOUR: &str =
            "- 🖼️ [Visual diff](https://github.com/example/project/pull/7/artifacts/4).";
        const SPEC: &str = "- See [spec](https://github.com/example/project/blob/abc/spec.md).";
        let lead = "## Summary\n\nSynthetic lead.\nSecond line.\n\n";
        // (name, description, PATCH status, recorded link, description after)
        for (name, before, edit, link, after) in [
            (
                "insert before the spec line",
                format!("{lead}{SPEC}\n\n## Why\n\nBecause.\n"),
                200,
                "written",
                Some(format!("{lead}{REPORT}\n{SPEC}\n\n## Why\n\nBecause.\n")),
            ),
            (
                "insert after a lead alone",
                "Synthetic lead.\n\n## Why\n\nBecause.".to_owned(),
                200,
                "written",
                Some(format!("Synthetic lead.\n\n{REPORT}\n\n## Why\n\nBecause.")),
            ),
            (
                "insert after a lead that a heading follows",
                "Synthetic lead.\n## Why".to_owned(),
                200,
                "written",
                Some(format!("Synthetic lead.\n\n{REPORT}\n\n## Why")),
            ),
            (
                "insert after another link line",
                format!("{lead}{TOUR}\n{SPEC}\n"),
                200,
                "written",
                Some(format!("{lead}{TOUR}\n{REPORT}\n{SPEC}\n")),
            ),
            (
                "the same line again changes nothing",
                format!("{lead}{REPORT}\n{SPEC}\n"),
                200,
                "present",
                None,
            ),
            (
                "a new URL replaces the old line",
                format!("{lead}{OLD}\n{SPEC}\n"),
                200,
                "written",
                Some(format!("{lead}{REPORT}\n{SPEC}\n")),
            ),
            (
                "no paragraph puts the line at the top",
                format!("## Summary\n\n{SPEC}\n"),
                200,
                "written",
                Some(format!("{REPORT}\n\n## Summary\n\n{SPEC}\n")),
            ),
            (
                "an empty description holds the line alone",
                String::new(),
                200,
                "written",
                Some(REPORT.to_owned()),
            ),
            (
                "CRLF line ends stay",
                "Synthetic lead.\r\n\r\n## Why\r\n".to_owned(),
                200,
                "written",
                Some(format!("Synthetic lead.\r\n\r\n{REPORT}\r\n\r\n## Why\r\n")),
            ),
            (
                "a refused edit is recorded",
                format!("{lead}{SPEC}\n"),
                422,
                "failed",
                Some(format!("{lead}{REPORT}\n{SPEC}\n")),
            ),
        ] {
            let server = host_fixture::Server::new();
            let dir = crate::testutil::temp_repo("artifact-link");
            server.respond_path(
                &PUT.replace("ADLC%20run%20report", "Visual%20code%20tour"),
                201,
                json!({"number": 3}),
            );
            server.respond_path(PULL, 200, json!({"body": before}));
            server.respond_path(EDIT, edit, json!({}));
            let record = artifacts::publish(
                &dir,
                &host(&server),
                (7, "https://github.com/example/project/pull/7"),
                tour::NAME,
                "<!doctype html>",
                Some("abc"),
            );
            assert_eq!(record["status"], "published", "{name}");
            assert_eq!(record["descriptionLink"], link, "{name}: {record}");
            let edits: Vec<Value> = server
                .bodies
                .lock()
                .unwrap()
                .iter()
                .filter(|body| body.get("type").is_none())
                .cloned()
                .collect();
            let sent = edits.first().and_then(|body| body["body"].as_str());
            assert_eq!(sent, after.as_deref(), "{name}");
            assert!(edits.len() <= 1, "{name}");
        }
    }

    /// Synthetic fixtures for the artifact levels: a model list in a JSON data file and its
    /// test, a change that adds a call across modules, and a change with an unplanned file.
    #[test]
    fn each_level_publishes_only_the_artifacts_that_add_something() {
        use ArtifactsLevel::{Complex, Every, Most};
        const REPORT: &str = "PUT /repos/example/project/pulls/7/artifacts/ADLC%20run%20report";
        const TOUR: &str = "PUT /repos/example/project/pulls/7/artifacts/Visual%20code%20tour";
        const INTENT: &str = "Synthetic intent that the report never copies.";
        type Files = &'static [(&'static str, &'static str)];
        // (name, base files, changed files, planned scope)
        let fixtures: [(&str, Files, Files, &[&str]); 3] = [
            (
                "model list",
                &[
                    ("config/models.json", "[\"model-a\"]\n"),
                    (
                        "tests/models.test.ts",
                        "expect(models).toEqual([\"model-a\"]);\n",
                    ),
                ],
                &[
                    ("config/models.json", "[\"model-a\", \"model-b\"]\n"),
                    (
                        "tests/models.test.ts",
                        "expect(models).toEqual([\"model-a\", \"model-b\"]);\n",
                    ),
                ],
                &["config/models.json", "tests/models.test.ts"],
            ),
            (
                "cross-module call",
                &[
                    (
                        "src/billing/invoice.ts",
                        "export function total(n: number) {\n  return n;\n}\n",
                    ),
                    ("src/money/format.ts", "export const cents = 100;\n"),
                ],
                &[
                    (
                        "src/billing/invoice.ts",
                        "import { round } from \"../money/round\";\n\nexport function total(n: number) {\n  return round(n);\n}\n",
                    ),
                    (
                        "src/money/round.ts",
                        "export function round(n: number) {\n  return Math.round(n);\n}\n",
                    ),
                ],
                &["src/"],
            ),
            (
                "unplanned file",
                &[("src/a.ts", "export const a = 1;\n")],
                &[
                    ("src/a.ts", "export const a = 2;\n"),
                    ("docs/notes.md", "A note.\n"),
                ],
                &["src/a.ts"],
            ),
        ];
        let yes = |confidence: f64| json!({"answer": "yes", "confidence": confidence}).to_string();
        // (fixture, level, judge reply, run report, tour)
        for (fixture, level, reply, report, tour) in [
            (0, Complex, None, false, false),
            (0, Most, None, false, false),
            (0, Every, None, true, true),
            (1, Complex, Some(yes(0.95)), false, true),
            (1, Complex, Some(yes(0.7)), false, false),
            (1, Most, Some(yes(0.7)), false, true),
            (1, Most, None, false, false),
            (1, Every, None, true, true),
            (2, Complex, None, true, false),
            (2, Most, None, true, false),
            (2, Every, None, true, true),
        ] {
            let (name, base, change, scope) = fixtures[fixture];
            let name = format!("{name} at {}", level.as_str());
            let repo = crate::testutil::temp_repo("artifact-levels");
            let write = |files: Files| {
                for (path, text) in files {
                    let path = repo.join(path);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, text).unwrap();
                }
            };
            let commit = |message: &str| {
                git(&repo, &["add", "-A"]).unwrap();
                git(
                    &repo,
                    &["commit", "--quiet", "--no-gpg-sign", "-m", message],
                )
                .unwrap();
            };
            write(base);
            commit("Synthetic base");
            let dir = repo.join(".git/run");
            std::fs::create_dir_all(&dir).unwrap();
            adlc_packs::changes::record_base(&repo, &dir).unwrap();
            write(change);
            let folder = repo.join(format!(".adlc/changes/{}", PullRun::RUN));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(
                folder.join("ticket.json"),
                json!({"title": "Synthetic change", "scope": scope}).to_string(),
            )
            .unwrap();
            std::fs::write(
                folder.join("spec.md"),
                format!("# Spec\n\n## Intent\n\n{INTENT}\n"),
            )
            .unwrap();
            commit("Synthetic build");
            let head = read_git(&repo, &["rev-parse", "HEAD"]).unwrap();
            // The level that `start` set for the run wins over every setting.
            std::fs::write(
                dir.join("state.json"),
                json!({"branch": "main", artifacts::RUN_LEVEL_FIELD: level.as_str()}).to_string(),
            )
            .unwrap();

            // The judge answers only where the rules cannot decide.
            let question = tour::judge_question(&repo, &dir, PullRun::RUN, false);
            assert_eq!(question.is_some(), fixture == 1 && level != Every, "{name}");
            if let Some(question) = question {
                tour::record_verdict(&dir, &question, reply.as_deref());
                assert!(
                    tour::judge_question(&repo, &dir, PullRun::RUN, false).is_none(),
                    "{name}: one question per tree"
                );
            }
            let asked = tour::sentence(&repo, &dir, PullRun::RUN, false);
            assert_eq!(asked.is_some(), tour, "{name}: {asked:?}");
            if tour {
                let paths: Vec<&str> = change.iter().map(|(path, _)| *path).collect();
                let modules: Vec<Value> = paths
                    .iter()
                    .enumerate()
                    .map(|(i, path)| json!({"id": format!("m{i}"), "label": format!("Module {i}"), "paths": [path], "change": "modified"}))
                    .collect();
                let graph = json!({"schema": tour::SCHEMA, "summary": "Module 0 now reaches module 1.",
                    "modules": modules,
                    "flows": [{"from": "m0", "to": "m1", "label": "call", "state": "after"}],
                    "couplingNotes": [],
                    "stops": [{"title": "Look", "path": paths[0], "startLine": 1, "endLine": 1, "why": "The change starts here."}]});
                let notice = tour::submit(&repo, &dir, PullRun::RUN, &graph).unwrap();
                assert!(notice.contains("accepted"), "{name}: {notice}");
            }

            let server = host_fixture::Server::new();
            server.respond_path(REPORT, 201, json!({"number": 3}));
            server.respond_path(TOUR, 201, json!({"number": 4}));
            let records = artifacts::publish_all(
                &repo,
                &dir,
                PullRun::RUN,
                level,
                &host(&server),
                (7, "https://github.com/example/project/pull/7"),
                &head,
            );
            let names: Vec<&str> = records.iter().filter_map(|r| r["name"].as_str()).collect();
            // The report goes out at every level. `report` says whether it holds the detail.
            let wanted: Vec<&str> = [(true, run_report::NAME), (tour, tour::NAME)]
                .into_iter()
                .filter_map(|(on, name)| on.then_some(name))
                .collect();
            assert_eq!(names, wanted, "{name}");
            let page = server.bodies.lock().unwrap()[0]["body"]
                .as_str()
                .unwrap()
                .to_owned();
            assert_eq!(page.contains("What is unusual"), report, "{name}");
            // The report links the spec and copies none of it.
            for body in server.bodies.lock().unwrap().iter() {
                assert!(!body["body"].as_str().unwrap().contains(INTENT), "{name}");
            }
        }
    }

    #[test]
    fn a_checked_tour_is_kept_by_tree_and_published_with_the_pull_request() {
        const TOUR: &str = "PUT /repos/example/project/pulls/7/artifacts/Visual%20code%20tour";
        let graph = |path: &str| {
            json!({"schema": tour::SCHEMA, "summary": "Config only.",
                "modules": [{"id": "config", "label": "Config", "paths": [path], "change": "modified"}],
                "flows": [], "couplingNotes": [],
                // The fixture's commit changes no section, so the tour holds no stop.
                "stops": []})
        };
        // A refused answer asks again; the second refusal lets the run go on.
        let pull = PullRun::new(Some("{}"), "{}", "Update", "Synthetic change");
        let first = tour::submit(&pull.repo, &pull.dir, PullRun::RUN, &graph("src/none.rs"));
        assert_eq!(first.unwrap_err().code, "architecture-tour");
        let second =
            tour::submit(&pull.repo, &pull.dir, PullRun::RUN, &graph("src/none.rs")).unwrap();
        assert!(second.contains("goes on without it"), "{second}");

        let pull = PullRun::new(Some("{}"), "{}", "Update", "Synthetic change");
        let accepted = tour::submit(
            &pull.repo,
            &pull.dir,
            PullRun::RUN,
            &graph(".adlc/config.json"),
        )
        .unwrap();
        assert!(accepted.contains("accepted"), "{accepted}");
        pull.server.respond_path(TOUR, 201, json!({"number": 5}));
        let settings = Settings {
            pull_request_artifacts: Some(ArtifactsLevel::Every),
            ..Settings::default()
        };
        let outcome = check_with(
            &CheckCtx {
                eval: None,
                top: &pull.repo,
                run: PullRun::RUN,
                folder: PullRun::RUN,
                state_dir: &pull.dir,
                answers: &[],
                on_done: true,
            },
            &host(&pull.server),
            &settings,
        );
        assert_eq!(outcome, Outcome::Pass);
        let names: Vec<String> = artifacts::recorded(&pull.dir)
            .iter()
            .map(|r| r["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["ADLC run report", "Visual code tour"]);
        let body = pull
            .server
            .bodies
            .lock()
            .unwrap()
            .iter()
            .find(|b| {
                b["body"]
                    .as_str()
                    .is_some_and(|h| h.contains("Architecture tour"))
            })
            .cloned()
            .expect("the tour page");
        assert!(body["body"].as_str().unwrap().contains("did not verify"));
    }

    #[test]
    fn a_screenshot_request_posts_the_base_comment_once() {
        const COMMENTS: &str = "/repos/example/project/issues/7/comments";
        let tool = r#"{"screenshots":{"comment":"[take shots]"}}"#;
        let working = r#"{"screenshots":{"comment":"[branch shots]"}}"#;
        // (name, base config, request, earlier comments, post status, posts, passes)
        for (name, base, request, earlier, status, posts, passes) in [
            (
                "asked",
                tool,
                "Attach a screenshot.",
                json!([]),
                201,
                true,
                true,
            ),
            (
                "posted before",
                tool,
                "Attach a screenshot.",
                json!([{"body":" [take shots]\n"}]),
                201,
                false,
                true,
            ),
            (
                "not asked",
                tool,
                "Add a badge.",
                json!([]),
                201,
                false,
                true,
            ),
            (
                "no tool",
                "{}",
                "Attach a screenshot.",
                json!([]),
                201,
                false,
                true,
            ),
            (
                "host refuses",
                tool,
                "Attach a screenshot.",
                json!([]),
                403,
                true,
                false,
            ),
        ] {
            let pull = PullRun::new(Some(base), working, "Update", "Synthetic change");
            std::fs::write(pull.dir.join("request.txt"), request).unwrap();
            pull.server
                .respond_path(&format!("GET {COMMENTS}?per_page=100&page=1"), 200, earlier);
            pull.server
                .respond_path(&format!("POST {COMMENTS}"), status, json!({}));
            let outcome = pull.check();
            // The run report's artifact goes out too; only comments count here.
            let posted: Vec<Value> = pull
                .server
                .bodies
                .lock()
                .unwrap()
                .iter()
                .filter(|body| body.get("type").is_none())
                .cloned()
                .collect();
            // Only the run base's comment is posted, never the working tree's.
            assert_eq!(
                posted,
                if posts {
                    vec![json!({"body":"[take shots]"})]
                } else {
                    vec![]
                },
                "{name}"
            );
            let log = std::fs::read_to_string(pull.dir.join("log.jsonl")).unwrap_or_default();
            assert_eq!(
                log.contains("screenshots-comment"),
                posts && passes,
                "{name}: {log}"
            );
            if passes {
                assert_eq!(outcome, Outcome::Pass, "{name}");
                continue;
            }
            let Outcome::NotReady { message, next } = &outcome else {
                panic!("{name}: {outcome:?}");
            };
            assert!(message.contains("screenshot comment"), "{name}: {message}");
            assert!(
                next.contains("gh pr comment 7 --body-file"),
                "{name}: {next}"
            );
            assert_eq!(
                std::fs::read_to_string(pull.dir.join(screenshots::COMMENT_FILE)).unwrap(),
                "[take shots]",
                "{name}"
            );
        }
    }

    struct SyncCheckHost(Vec<PullRequest>);
    impl PullRequests for SyncCheckHost {
        fn for_commit(&self, _: &str) -> Result<Vec<PullRequest>, Refusal> {
            Ok(self.0.clone())
        }
    }

    /// A certified run on branch `change`, with a bare origin whose default branch is one
    /// commit ahead of the run branch.
    fn base_sync_unit_fixture() -> (crate::testutil::Scratch, std::path::PathBuf, String) {
        let repo = crate::testutil::temp_repo("pr-base-sync");
        git(&repo, &["symbolic-ref", "HEAD", "refs/heads/main"]).unwrap();
        git(
            &repo,
            &[
                "commit",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                "Synthetic base",
            ],
        )
        .unwrap();
        let remote = repo.join(".git/remote.git");
        git(
            &repo,
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                remote.to_str().unwrap(),
            ],
        )
        .unwrap();
        git(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        )
        .unwrap();
        git(&repo, &["push", "--quiet", "origin", "main"]).unwrap();
        git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]).unwrap();
        git(&repo, &["checkout", "--quiet", "-b", "change"]).unwrap();
        let dir = repo.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("state.json"), r#"{"branch":"change"}"#).unwrap();
        adlc_packs::changes::record_base(&repo, &dir).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("src/lib.rs"), "pub fn run() -> u32 { 1 }\n").unwrap();
        git(&repo, &["add", "--", "src/lib.rs"]).unwrap();
        git(
            &repo,
            &[
                "commit",
                "--quiet",
                "--no-gpg-sign",
                "-m",
                "Synthetic change",
            ],
        )
        .unwrap();
        let certified = git(&repo, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_owned();
        adlc_evidence::close_run(&adlc_evidence::CloseRun {
            repo: &repo,
            ticket: PullRun::RUN,
            branch: Some("change"),
            signals: &[],
            signer: &adlc_evidence::Signer::Unsigned,
            namespace: adlc_evidence::Namespace::Adlc,
        });
        let clone = repo.join(".git/person");
        git(
            &repo,
            &[
                "clone",
                "--quiet",
                remote.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        )
        .unwrap();
        git(&clone, &["config", "user.name", "Person"]).unwrap();
        git(&clone, &["config", "user.email", "person@example.org"]).unwrap();
        git(&clone, &["config", "commit.gpgsign", "false"]).unwrap();
        std::fs::write(clone.join("default-only.md"), "# Default branch\n").unwrap();
        git(&clone, &["add", "--", "default-only.md"]).unwrap();
        git(
            &clone,
            &["commit", "--quiet", "-m", "Advance the default branch"],
        )
        .unwrap();
        git(&clone, &["push", "--quiet", "origin", "main"]).unwrap();
        (repo, dir, certified)
    }

    #[test]
    fn base_sync_update_continues_only_for_a_verified_head_with_enough_reply_time() {
        for (name, left_secs, pass) in [
            ("enough reply time", Some(600), true),
            ("too little reply time", Some(30), false),
        ] {
            let (repo, dir, certified) = base_sync_unit_fixture();
            let folder = adlc_evidence::run_folder::name(PullRun::RUN, None);
            let ctx = CheckCtx {
                eval: None,
                top: &repo,
                run: PullRun::RUN,
                folder: &folder,
                state_dir: &dir,
                answers: &[],
                on_done: true,
            };
            let pull = PullRequest {
                number: 7,
                url: "https://github.com/example/project/pull/7".into(),
                head_ref: "change".into(),
                head_sha: certified,
                state: "open".into(),
                merged: false,
                draft: false,
                title: "Synthetic title".into(),
                body: "Synthetic change".into(),
            };
            let deadline = left_secs
                .map(|secs| adlc_base::clock::now() + std::time::Duration::from_secs(secs));
            let outcome = crate::timing::with_reply_deadline(deadline, || {
                check_with(&ctx, &SyncCheckHost(vec![pull]), &Settings::default())
            });
            if pass {
                assert_eq!(outcome, Outcome::Pass, "{name}: {outcome:?}");
                let record: Value =
                    serde_json::from_slice(&std::fs::read(dir.join("pull-request.json")).unwrap())
                        .unwrap();
                let remote_head = git(
                    &repo.join(".git/remote.git"),
                    &["rev-parse", "refs/heads/change"],
                )
                .unwrap()
                .trim()
                .to_owned();
                assert_eq!(record["headSha"], remote_head.as_str(), "{name}");
            } else {
                assert!(
                    matches!(outcome, Outcome::NotReady { ref message, ref next }
                        if message == "ADLC updated the branch."
                            && next == "ADLC updated the branch; call done again."),
                    "{name}: {outcome:?}"
                );
                assert!(!dir.join("pull-request.json").exists(), "{name}");
            }
        }
        // A pushed head that is not an update merge over the certified commit does not go on.
        let (repo, _, certified) = base_sync_unit_fixture();
        assert!(!continue_after_base_sync(&repo, &certified, &certified));
    }
}
