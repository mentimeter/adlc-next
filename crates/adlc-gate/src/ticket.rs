use crate::git;
use crate::stack::{self, Candidate, Refusal};
use adlc_evidence::Error;
use adlc_signals::Diff;
use serde_json::Value;
use std::path::Path;

/// The run the gate judges.
pub(crate) struct Found {
    pub id: String,
    pub ticket: Value,
    /// Set when the branch also carries merged parent tickets (§10, "Stacked pull requests").
    pub stacked: Option<stack::Stacked>,
}

const REBASE: &str = "Rebase this branch onto the base without the parent's commits, for example `git rebase --onto main <parent branch>`, then retry verify.";

pub(crate) fn find(top: &Path, base: &str, head: &str, diff: &Diff) -> Result<Found, Error> {
    let paths: Vec<_> = diff
        .files
        .iter()
        .filter_map(|f| {
            let rest = f.path.strip_prefix(".adlc/changes/")?;
            let (id, file) = rest.split_once('/')?;
            (file == "ticket.json").then_some((id, f.path.as_str()))
        })
        .collect();
    match paths.as_slice() {
        [] => Err(Error {
            message: "Expected one changed ticket.json; run adlc-next on this branch and commit its ticket.".into(),
            next: "Make the change through an adlc-next run on this branch and commit its ticket, or ignore this finding in warn mode.".into(),
        }),
        [(id, path)] => Ok(Found {
            id: (*id).into(),
            ticket: read(top, head, id, path)?,
            stacked: None,
        }),
        _ => stacked(top, base, head, &paths),
    }
}

fn stacked(top: &Path, base: &str, head: &str, paths: &[(&str, &str)]) -> Result<Found, Error> {
    let mut candidates = Vec::with_capacity(paths.len());
    for (id, path) in paths {
        // A merged ticket's parent link comes from the trusted base. Only the
        // selected ticket must be valid; the links here only choose it.
        let on_base = git::file(top, base, path)?;
        let merged = on_base.is_some();
        let bytes = match on_base {
            Some(bytes) => Some(bytes),
            None => git::file(top, head, path)?,
        };
        candidates.push(Candidate {
            id: (*id).into(),
            parent: bytes.as_deref().and_then(parent),
            merged,
        });
    }
    let ids = |merged: bool| {
        candidates
            .iter()
            .filter(|c| c.merged == merged)
            .map(|c| crate::report::name(&c.id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    match stack::select(&candidates) {
        Ok(selected) => {
            let (id, path) = paths
                .iter()
                .find(|(id, _)| *id == selected.child)
                .expect("selected child is a candidate");
            Ok(Found {
                id: selected.child.clone(),
                ticket: read(top, head, id, path)?,
                stacked: Some(selected),
            })
        }
        Err(refusal) => {
            let message = match refusal {
                Refusal::NoChild => format!(
                    "More than one ticket.json changed, and all of them are already on the base ({}); the gate cannot tell which run this pull request holds.",
                    ids(true)
                ),
                Refusal::SeveralChildren => format!(
                    "Expected one changed ticket.json; run adlc-next on this branch and commit its ticket. These changed tickets are not on the base: {}.",
                    ids(false)
                ),
                Refusal::MissingParent => format!(
                    "Run {} has no links.stack.parent, but the branch also changes the merged tickets of {}.",
                    ids(false),
                    ids(true)
                ),
                Refusal::WrongParent => {
                    let child = candidates.iter().find(|c| !c.merged).expect("one child");
                    format!(
                        "The links.stack.parent of run {} ({}) does not match the merged tickets on the branch ({}).",
                        crate::report::name(&child.id),
                        child
                            .parent
                            .as_deref()
                            .map_or("none".into(), crate::report::name),
                        ids(true)
                    )
                }
            };
            let next = match refusal {
                Refusal::SeveralChildren => format!(
                    "Keep only one run's ticket.json changed on this branch, then retry verify. For a stacked branch, merge the parent pull request first. {REBASE}"
                ),
                _ => REBASE.into(),
            };
            Err(Error { message, next })
        }
    }
}

fn parent(bytes: &[u8]) -> Option<String> {
    let ticket: Value = serde_json::from_slice(bytes).ok()?;
    ticket["links"]["stack"]["parent"]
        .as_str()
        .map(str::to_string)
}

fn read(top: &Path, head: &str, id: &str, path: &str) -> Result<Value, Error> {
    let bytes = git::file(top, head, path)?.ok_or_else(|| Error {
        message: "The changed ticket was deleted; restore ticket.json.".into(),
        next: "Restore the run's ticket.json from its commit, then retry verify.".into(),
    })?;
    adlc_ticket::ticket::from_bytes(&bytes, id).map_err(|_| Error {
        message: "Invalid ticket.json; fix it against adlc.ticket/1.".into(),
        next: "Fix ticket.json against adlc.ticket/1, commit it, then retry verify.".into(),
    })
}
