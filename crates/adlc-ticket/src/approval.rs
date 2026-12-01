use crate::{
    spec::{Section, Spec},
    ticket::{self, Decision},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Path, PathBuf},
};

/// The text an approval covers: the human part of the spec, above the `---`
/// line, and the owner's decision answers. The Appendix is not covered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    pub intent: String,
    pub done_when: String,
    pub behavior_choices: String,
    pub out_of_scope: String,
    pub known_gaps: Option<String>,
    pub changed_tests: Option<String>,
    pub outside_states: Option<String>,
    pub decisions: Vec<(String, String)>,
    /// Core-owned ticket record. Only its binding fields enter the digest.
    pub existing_work: Option<Value>,
}
#[derive(Debug)]
pub enum State {
    Approved,
    Ask { id: String, text: String },
    ChangeAsked,
}

pub struct Change {
    pub text: String,
    pub file: PathBuf,
}

/// Ends every approval request, so the owner knows what the approval leaves out.
pub const APPENDIX_NOTE: &str = "The Appendix, below the --- line in spec.md, says how the change is built. This approval does not cover it.";

pub fn change_id(now: &Covered) -> String {
    format!("change-{}", &now.hash()[7..19])
}

pub fn record_change(state_dir: &Path, now: &Covered, text: &str) -> io::Result<()> {
    std::fs::write(
        state_dir.join(format!("{}.txt", change_id(now))),
        text.as_bytes(),
    )
}

/// A change dispatch exists only for the currently rejected covered plan and
/// only after the owner has supplied the free-text change through the core.
pub fn planner_change(state_dir: &Path, now: &Covered, answers: &[(&str, &str)]) -> Option<Change> {
    let approval = id(now);
    let choice = answers.iter().rev().find(|(q, _)| *q == approval)?.1;
    if !choice.trim().eq_ignore_ascii_case("change")
        || request(state_dir, &approval).ok()?.hash() != now.hash()
    {
        return None;
    }
    let followup = change_id(now);
    let text = answers.iter().rev().find(|(q, _)| *q == followup)?.1;
    let file = state_dir.join(format!("{followup}.txt"));
    if std::fs::read(&file).ok()? != text.as_bytes() {
        return None;
    }
    Some(Change {
        text: text.into(),
        file,
    })
}
fn current(state_dir: &Path, id: &str, status: &str) -> io::Result<()> {
    ticket::write_json(
        &state_dir.join("current-approval.json"),
        &json!({"schema":"adlc.approval-current/1","id":id,"status":status}),
    )
}
/// A change remains authorized while its draft is being edited, even if the
/// draft no longer parses or no longer hashes to the rejected covered plan.
pub fn active_planner_change(state_dir: &Path, answers: &[(&str, &str)]) -> Option<Change> {
    let value: Value =
        serde_json::from_slice(&std::fs::read(state_dir.join("current-approval.json")).ok()?)
            .ok()?;
    if value["schema"] != "adlc.approval-current/1" || value["status"] != "change" {
        return None;
    }
    let covered = request(state_dir, value["id"].as_str()?).ok()?;
    planner_change(state_dir, &covered, answers)
}
pub fn record_person_approval(state_dir: &Path, now: &Covered) -> io::Result<()> {
    current(state_dir, &id(now), "approved")
}

/// The run-folder file that holds the Appendix checks as the owner approved them.
pub const APPROVED_CHECKS: &str = "approved-checks.json";

/// Freezes the spec's Appendix checks for the approval of `now`. Each new
/// approval replaces the file.
pub fn record_checks(state_dir: &Path, now: &Covered, spec: &Spec) -> io::Result<()> {
    let checks: Vec<_> = spec
        .checks()
        .into_iter()
        .map(|check| json!({"number": check.number, "command": check.command}))
        .collect();
    ticket::write_json(
        &state_dir.join(APPROVED_CHECKS),
        &json!({"schema": "adlc.approved-checks/1", "digest": now.hash(), "checks": checks}),
    )
}

/// Each Appendix check that differs from the checks frozen at approval. A run
/// folder without frozen checks compares nothing.
pub fn changed_checks(state_dir: &Path, spec: &Spec) -> Vec<crate::Problem> {
    let path = state_dir.join(APPROVED_CHECKS);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => return vec![unreadable_checks(&error.to_string())],
    };
    let frozen = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .filter(|value| value["schema"] == "adlc.approved-checks/1")
        .and_then(|value| {
            value["checks"]
                .as_array()?
                .iter()
                .map(|check| {
                    let number = usize::try_from(check["number"].as_u64()?).ok()?;
                    Some((number, check["command"].as_str()?.to_string()))
                })
                .collect::<Option<std::collections::BTreeMap<_, _>>>()
        });
    let Some(frozen) = frozen else {
        return vec![unreadable_checks("the file is not adlc.approved-checks/1")];
    };
    let current = spec.checks();
    let mut problems = Vec::new();
    for check in &current {
        match frozen.get(&check.number) {
            Some(approved) if *approved == check.command => {}
            Some(approved) => problems.push(crate::spec::problem(
                Some(check.line),
                format!(
                    "Check {} changed after the owner approved the plan. The approved check is `{approved}`.",
                    check.number
                ),
                format!(
                    "Restore Check {}: `{approved}` under ### Checks in the Appendix, then call done.",
                    check.number
                ),
            )),
            None => problems.push(crate::spec::problem(
                Some(check.line),
                format!(
                    "Check {} was added after the owner approved the plan.",
                    check.number
                ),
                format!(
                    "Remove Check {} from ### Checks in the Appendix, then call done.",
                    check.number
                ),
            )),
        }
    }
    for (number, approved) in &frozen {
        if !current.iter().any(|check| check.number == *number) {
            problems.push(crate::spec::problem(
                None,
                format!("Check {number} was removed after the owner approved the plan."),
                format!(
                    "Restore Check {number}: `{approved}` under ### Checks in the Appendix, then call done."
                ),
            ));
        }
    }
    problems
}

fn unreadable_checks(reason: &str) -> crate::Problem {
    crate::Problem {
        file: APPROVED_CHECKS,
        line: None,
        message: format!("Cannot read the checks frozen at approval: {reason}."),
        next: "Ask the owner to restart the run with /adlc-next.".into(),
    }
}

pub(crate) fn canonical(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<_> = text.lines().map(str::trim_end).collect();
    let start = lines
        .iter()
        .position(|line| !line.is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|line| !line.is_empty())
        .map_or(start, |i| i + 1);
    lines[start..end].join("\n")
}

pub fn covered(spec: &Spec, decisions: &[Decision]) -> Covered {
    let text = |section| canonical(spec.section(section).unwrap_or_default());
    Covered {
        intent: text(Section::Intent),
        done_when: text(Section::DoneWhen),
        behavior_choices: text(Section::BehaviorChoices),
        out_of_scope: text(Section::OutOfScope),
        known_gaps: spec.section(Section::KnownGaps).map(canonical),
        changed_tests: spec.section(Section::ChangedTests).map(canonical),
        outside_states: spec.section(Section::OutsideStates).map(canonical),
        decisions: decisions
            .iter()
            .map(|d| (d.id.clone(), d.answer.clone()))
            .collect(),
        existing_work: None,
    }
    .normalized()
}

/// Includes the core-owned existing-work binding when the ticket has one.
pub fn covered_ticket(spec: &Spec, ticket: &Value) -> Covered {
    let mut result = covered(spec, &ticket::decisions(ticket));
    result.existing_work = ticket.get("existingWork").cloned();
    result
}

impl Covered {
    pub(crate) fn normalized(&self) -> Self {
        let mut decisions: Vec<_> = self
            .decisions
            .iter()
            .map(|(id, answer)| (id.clone(), canonical(answer)))
            .collect();
        decisions.sort_by(|a, b| a.0.cmp(&b.0));
        Self {
            intent: canonical(&self.intent),
            done_when: canonical(&self.done_when),
            behavior_choices: canonical(&self.behavior_choices),
            out_of_scope: canonical(&self.out_of_scope),
            known_gaps: self.known_gaps.as_deref().map(canonical),
            changed_tests: self.changed_tests.as_deref().map(canonical),
            outside_states: self.outside_states.as_deref().map(canonical),
            decisions,
            existing_work: self.existing_work.clone(),
        }
    }
    /// The human sections in spec order, with their headings.
    pub fn sections(&self) -> [(&'static str, &str); 7] {
        [
            (Section::Intent.name(), &self.intent),
            (Section::DoneWhen.name(), &self.done_when),
            (Section::BehaviorChoices.name(), &self.behavior_choices),
            (Section::OutOfScope.name(), &self.out_of_scope),
            (
                Section::KnownGaps.name(),
                self.known_gaps.as_deref().unwrap_or_default(),
            ),
            (
                Section::ChangedTests.name(),
                self.changed_tests.as_deref().unwrap_or_default(),
            ),
            (
                Section::OutsideStates.name(),
                self.outside_states.as_deref().unwrap_or_default(),
            ),
        ]
    }
    pub fn changed_test_paths(&self) -> impl Iterator<Item = &str> {
        self.changed_test_entries().map(|(path, _)| path)
    }

    /// Paths and reasons from the covered spec, in the owner's reading order.
    pub fn changed_test_entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.changed_tests
            .as_deref()
            .unwrap_or_default()
            .lines()
            .filter_map(crate::spec::changed_test_entry)
    }
    /// All covered text, as the owner reads it. An empty section is left out.
    pub fn text(&self) -> String {
        let now = self.normalized();
        let mut text = String::new();
        for (name, body) in now.sections() {
            if !body.is_empty() {
                text.push_str(&format!(
                    "## {name}
{body}

"
                ));
            }
        }
        for (id, answer) in &now.decisions {
            text.push_str(&format!(
                "Decision {id}
{answer}

"
            ));
        }
        let existing = now.existing_work_text();
        if !existing.is_empty() {
            text.push_str(&existing);
            text.push_str("\n\n");
        }
        text.push_str(APPENDIX_NOTE);
        text
    }
    pub fn hash(&self) -> String {
        let normalized = self.normalized();
        let mut hash = Sha256::new();
        hash.update(b"adlc.approval/2");
        let mut field = |text: &str| {
            hash.update(format!("{}:", text.len()).as_bytes());
            hash.update(text.as_bytes());
        };
        for (_, body) in normalized.sections().into_iter().take(4) {
            field(body);
        }
        for (id, answer) in &normalized.decisions {
            field(id);
            field(answer);
        }
        // Omit the part entirely for older and normal-run approvals.
        if let Some(gaps) = &normalized.known_gaps {
            field("known-gaps");
            field(gaps);
        }
        if let Some(tests) = &normalized.changed_tests {
            field("changed-tests");
            field(tests);
        }
        if let Some(states) = &normalized.outside_states {
            field("outside-states");
            field(states);
        }
        if let Some(work) = &normalized.existing_work {
            field("existing-work");
            for key in ["base", "head", "patchId"] {
                field(work[key].as_str().unwrap_or_default());
            }
            field(work["owner"]["kind"].as_str().unwrap_or_default());
            field(&work["commitCount"].to_string());
            field(&work["owner"]["pullRequest"]["number"].to_string());
            field(work["owner"]["reason"].as_str().unwrap_or_default());
            let mut logins: Vec<_> = work["owner"]["approvers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["login"].as_str())
                .collect();
            logins.sort_unstable();
            field(&logins.len().to_string());
            for login in logins {
                field(login);
            }
            field(work["intent"]["source"].as_str().unwrap_or_default());
        }
        format!("sha256:{:x}", hash.finalize())
    }
    fn json(&self) -> Value {
        let mut value = json!({"intent":self.intent,"doneWhen":self.done_when,"behaviorChoices":self.behavior_choices,"outOfScope":self.out_of_scope,"decisions":self.decisions});
        if let Some(gaps) = &self.known_gaps {
            value["knownGaps"] = json!(gaps);
        }
        if let Some(tests) = &self.changed_tests {
            value["changedTests"] = json!(tests);
        }
        if let Some(states) = &self.outside_states {
            value["outsideStates"] = json!(states);
        }
        if let Some(work) = &self.existing_work {
            value["existingWork"] = work.clone();
        }
        value
    }
    fn from_json(value: &Value) -> io::Result<Self> {
        let invalid = || {
            io::Error::other(
                "Invalid approval request. Restore the run's approval files before continuing.",
            )
        };
        let text = |key: &str| value[key].as_str().map(String::from).ok_or_else(invalid);
        Ok(Self {
            intent: text("intent")?,
            done_when: text("doneWhen")?,
            behavior_choices: text("behaviorChoices")?,
            out_of_scope: text("outOfScope")?,
            known_gaps: value
                .get("knownGaps")
                .map(|_| text("knownGaps"))
                .transpose()?,
            changed_tests: value
                .get("changedTests")
                .map(|_| text("changedTests"))
                .transpose()?,
            outside_states: value
                .get("outsideStates")
                .map(|_| text("outsideStates"))
                .transpose()?,
            decisions: value["decisions"]
                .as_array()
                .ok_or_else(invalid)?
                .iter()
                .map(|entry| {
                    let pair = entry
                        .as_array()
                        .filter(|p| p.len() == 2)
                        .ok_or_else(invalid)?;
                    Ok((
                        pair[0].as_str().ok_or_else(invalid)?.into(),
                        pair[1].as_str().ok_or_else(invalid)?.into(),
                    ))
                })
                .collect::<io::Result<_>>()?,
            existing_work: value.get("existingWork").cloned(),
        })
    }

    pub fn existing_work_text(&self) -> String {
        let Some(work) = &self.existing_work else {
            return String::new();
        };
        let short = |key| {
            work[key]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(12)
                .collect::<String>()
        };
        let owner = &work["owner"];
        let owner_line = if owner["kind"] == "pr-approvers" {
            let mut logins: Vec<_> = owner["approvers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["login"].as_str())
                .collect();
            logins.sort_unstable();
            format!(
                "Owner: approved on GitHub by {} at {}, pull request #{} (recorded by the run, not checked).",
                logins.join(", "),
                short("head"),
                owner["pullRequest"]["number"]
            )
        } else {
            let reason = match owner["reason"].as_str().unwrap_or_default() {
                "no-token" => "no GitHub token was available",
                "no-github-origin" => "origin was not a GitHub repository",
                "head-not-pushed" => "the head was not pushed to GitHub",
                "no-open-pull-request" => "no open pull request when the run started",
                "several-pull-requests" => "several pull requests matched the branch",
                "too-many-reviews" => "the pull request had too many reviews to read",
                "no-approval-of-head" => "no person approved this head on GitHub",
                _ => "GitHub could not be read",
            };
            format!("Owner: the person who ran it ({reason}).")
        };
        let intent = match work["intent"]["source"].as_str().unwrap_or_default() {
            "request" => "your request",
            "pull-request" => "the pull request description",
            "commits" => "the commit messages",
            _ => "the owner's answer",
        };
        format!(
            "Base: {}\nHead: {}\nCommits: {}\n{owner_line}\nIntent: from {intent}.",
            short("base"),
            short("head"),
            work["commitCount"]
        )
    }
}

pub fn diff(before: &Covered, after: &Covered) -> String {
    crate::diff::covered(before, after)
}
fn id(now: &Covered) -> String {
    format!("approval-{}", &now.hash()[7..19])
}
fn request_path(state_dir: &Path, id: &str) -> Option<PathBuf> {
    let suffix = id.strip_prefix("approval-")?;
    (suffix.len() == 12 && suffix.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| state_dir.join("approvals").join(format!("{suffix}.json")))
}
fn request(state_dir: &Path, id: &str) -> io::Result<Covered> {
    let path = request_path(state_dir, id)
        .ok_or_else(|| io::Error::other("Invalid approval id. Ask for a new approval."))?;
    let value: Value =
        serde_json::from_str(&std::fs::read_to_string(path)?).map_err(io::Error::other)?;
    let covered = Covered::from_json(&value["covered"])?;
    if value["hash"] != covered.hash() || self::id(&covered) != id {
        return Err(io::Error::other(
            "Approval hash mismatch. Restore the run's approval request before continuing.",
        ));
    }
    Ok(covered)
}

/// An older request may have the same chat rendering as the current request.
/// Let the caller rule out that ambiguity without changing the covered digest.
pub fn any_other_request(
    state_dir: &Path,
    current_id: &str,
    matches: impl Fn(&Covered) -> bool,
) -> io::Result<bool> {
    for entry in std::fs::read_dir(state_dir.join("approvals"))? {
        let name = entry?.file_name();
        let Some(suffix) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        let id = format!("approval-{suffix}");
        if id != current_id
            && request_path(state_dir, &id).is_some()
            && matches(&request(state_dir, &id)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn holds(state_dir: &Path, now: &Covered, answers: &[(&str, &str)]) -> bool {
    let id = id(now);
    answers
        .iter()
        .rev()
        .find(|(question, _)| *question == id)
        .is_some_and(|(_, answer)| answer.trim().eq_ignore_ascii_case("approve"))
        && request(state_dir, &id).is_ok_and(|saved| saved.hash() == now.hash())
}

pub fn decide(state_dir: &Path, now: &Covered, answers: &[(&str, &str)]) -> io::Result<State> {
    if holds(state_dir, now, answers) {
        current(state_dir, &id(now), "approved")?;
        return Ok(State::Approved);
    }
    let id = id(now);
    if answers
        .iter()
        .rev()
        .find(|(q, _)| *q == id)
        .is_some_and(|(_, a)| a.trim().eq_ignore_ascii_case("change"))
    {
        current(state_dir, &id, "change")?;
        return Ok(State::ChangeAsked);
    }
    let previous = ["approve", "change"].into_iter().find_map(|choice| {
        answers
            .iter()
            .rev()
            .find(|(q, a)| q.starts_with("approval-") && a.trim().eq_ignore_ascii_case(choice))
            .map(|(q, _)| *q)
    });
    let now = now.normalized();
    // A request saved before the covered text changed shape cannot be read.
    // Then show the full text: the owner reads more, never less.
    let text = match previous.map(|previous| request(state_dir, previous)) {
        Some(Ok(before)) => format!("{}\n{APPENDIX_NOTE}", diff(&before, &now)),
        _ => now.text(),
    };
    let path = request_path(state_dir, &id).expect("hash ids are safe filenames");
    std::fs::create_dir_all(path.parent().unwrap())?;
    match request(state_dir, &id) {
        Ok(saved) if saved.hash() == now.hash() => {}
        Ok(_) => {
            return Err(io::Error::other(
                "Approval id collision. Ask the owner to start a new run.",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            ticket::write_json(&path, &json!({"hash":now.hash(),"covered":now.json()}))?
        }
        Err(e) => return Err(e),
    }
    current(state_dir, &id, "ask")?;
    Ok(State::Ask {
        id,
        text: format!("Approve this plan, or choose change.\n\n{text}"),
    })
}
