//! The findings that reviewers returned before the run stopped (contract §7.1, "Stop a run").
//!
//! A stopped run never reaches the review round that would decide on them: the answers of a
//! pre-review that `review` has not read, and the findings of an open round. At the stop,
//! ADLC keeps each of them as a not-fixed finding with its own stable id, so the run record and
//! `status` list them.
use crate::{
    Result,
    findings::Finding,
    packet::Packet,
    state::{self, Group, Phase, Unfixed},
    step::Kind,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The file in the run's state folder that keeps the findings.
pub const FILE: &str = "stopped-findings.json";
/// The schema of [`FILE`].
pub const SCHEMA: &str = "adlc.stopped-findings/1";
/// The reason of each kept finding.
pub const REASON: &str = "stopped: the run stopped before a review round checked this finding";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    step: String,
    entry: Unfixed,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: String,
    entries: Vec<Kept>,
}

fn read(run_dir: &Path) -> Option<Vec<Kept>> {
    let bytes = std::fs::read(run_dir.join(FILE)).ok()?;
    serde_json::from_slice::<Record>(&bytes)
        .ok()
        .filter(|record| record.schema == SCHEMA)
        .map(|record| record.entries)
}

/// The kept findings of `kind`, in id order. None before the stop.
pub(crate) fn entries(run_dir: &Path, kind: Kind) -> Vec<Unfixed> {
    read(run_dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|kept| kept.step == kind.id())
        .map(|kept| kept.entry)
        .collect()
}

fn unfixed(kind: Kind, n: u32, finding: Finding, tree: &str) -> Kept {
    Kept {
        step: kind.id().into(),
        entry: Unfixed {
            id: format!("{}{n}", kind.id_prefix()),
            group: Group::NotFixed,
            finding,
            reason: Some(REASON.into()),
            tree: Some(tree.into()),
            decision: None,
            design_change: false,
            fixed_in: None,
            kept_in_round: None,
            found_in_final_round: false,
        },
    }
}

/// The findings of each open round that have no stable id yet.
fn open_rounds(run_dir: &Path) -> Vec<Kept> {
    let mut kept = Vec::new();
    for kind in [Kind::Review, Kind::SecondOpinion] {
        let Some(saved) = state::load_kind(run_dir, kind).ok().flatten() else {
            continue;
        };
        if matches!(saved.phase, Phase::Passed | Phase::NotRun) {
            continue;
        }
        let mut n = saved.last_id;
        for finding in saved.round_findings() {
            if saved.unfixed.iter().any(|u| u.finding.id == finding.id) {
                continue;
            }
            n += 1;
            kept.push(unfixed(kind, n, finding, &saved.to));
        }
    }
    kept
}

/// The findings of the pre-review answers, when `review` has not read them. Each answer must
/// pass the checks of a round-1 answer, other than the proof of its call.
fn pre_review(top: &Path, run_dir: &Path, run: &str, folder: &str) -> Vec<Kept> {
    if state::load_kind(run_dir, Kind::Review)
        .ok()
        .flatten()
        .is_some()
    {
        return Vec::new();
    }
    let Some(meta) = crate::pre_review::load(run_dir).filter(|meta| !meta.adopted) else {
        return Vec::new();
    };
    let Ok(packet) = Packet::between(
        top,
        &meta.base,
        &meta.base,
        &meta.tree,
        (run, folder),
        1,
        &meta.tree,
    ) else {
        return Vec::new();
    };
    let findings = meta
        .reviewers
        .iter()
        .filter_map(|id| {
            let bytes = crate::pre_review::answer(&meta, id)?;
            crate::step::answer_findings(&packet, id, &bytes).ok()
        })
        .flatten()
        .collect();
    crate::findings::merge_duplicates(findings)
        .into_iter()
        .zip(1..)
        .map(|(finding, n)| unfixed(Kind::Review, n, finding, &meta.tree))
        .collect()
}

fn collect(top: &Path, run_dir: &Path, run: &str, folder: &str) -> Vec<Kept> {
    if let Some(kept) = read(run_dir) {
        return kept;
    }
    let mut kept = pre_review(top, run_dir, run, folder);
    kept.extend(open_rounds(run_dir));
    kept
}

/// The number of findings that [`keep`] keeps, without writing anything.
pub fn count(top: &Path, run_dir: &Path, run: &str, folder: &str) -> usize {
    collect(top, run_dir, run, folder).len()
}

/// Keeps the findings for a stopped run and returns their number. A second call keeps the
/// first call's findings.
pub fn keep(top: &Path, run_dir: &Path, run: &str, folder: &str) -> Result<usize> {
    if read(run_dir).is_some() {
        return Ok(count(top, run_dir, run, folder));
    }
    let entries = collect(top, run_dir, run, folder);
    if entries.is_empty() {
        return Ok(0);
    }
    let count = entries.len();
    state::write(
        run_dir,
        FILE,
        &Record {
            schema: SCHEMA.into(),
            entries,
        },
    )?;
    Ok(count)
}
