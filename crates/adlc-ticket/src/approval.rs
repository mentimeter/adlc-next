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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    pub done_when: String,
    pub out_of_scope: String,
    pub decisions: Vec<(String, String)>,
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
pub fn record_terminal_approval(state_dir: &Path, now: &Covered) -> io::Result<()> {
    current(state_dir, &id(now), "approved")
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
    Covered {
        done_when: canonical(spec.section(Section::DoneWhen).unwrap_or_default()),
        out_of_scope: canonical(spec.section(Section::OutOfScope).unwrap_or_default()),
        decisions: decisions
            .iter()
            .map(|d| (d.id.clone(), d.answer.clone()))
            .collect(),
    }
    .normalized()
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
            done_when: canonical(&self.done_when),
            out_of_scope: canonical(&self.out_of_scope),
            decisions,
        }
    }
    pub fn hash(&self) -> String {
        let normalized = self.normalized();
        let mut hash = Sha256::new();
        hash.update(b"adlc.approval/1");
        let mut field = |text: &str| {
            hash.update(format!("{}:", text.len()).as_bytes());
            hash.update(text.as_bytes());
        };
        field(&normalized.done_when);
        field(&normalized.out_of_scope);
        for (id, answer) in &normalized.decisions {
            field(id);
            field(answer);
        }
        format!("sha256:{:x}", hash.finalize())
    }
    fn json(&self) -> Value {
        json!({"doneWhen":self.done_when,"outOfScope":self.out_of_scope,"decisions":self.decisions})
    }
    fn from_json(value: &Value) -> io::Result<Self> {
        let invalid = || {
            io::Error::other(
                "Invalid approval request. Restore the run's approval files before continuing.",
            )
        };
        Ok(Self {
            done_when: value["doneWhen"].as_str().ok_or_else(invalid)?.into(),
            out_of_scope: value["outOfScope"].as_str().ok_or_else(invalid)?.into(),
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
        })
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
    let text = if let Some(previous) = previous {
        diff(&request(state_dir, previous)?, &now)
    } else {
        let mut text = format!(
            "## Done when\n{}\n\n## Out of scope\n{}\n",
            now.done_when, now.out_of_scope
        );
        for (id, answer) in &now.decisions {
            text.push_str(&format!("\nDecision {id}\n{answer}\n"));
        }
        text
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
