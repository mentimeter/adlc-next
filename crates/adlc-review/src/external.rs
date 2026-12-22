//! External rule packs read from the run's base commit only (contract §11.2,
//! "External rule packs"). The reading itself is in [`adlc_packs::base_packs`]. This module
//! adds the prose that reaches the reviewers, the planner and the builder.

use crate::Result;
use crate::scrub::scrub;
use adlc_packs::external::{self, External, Loaded};
use std::collections::BTreeMap;
use std::path::Path;

pub use adlc_packs::base_packs::{CONFIG, base_choice, base_packs, load, read_folder};

/// The reviewer prose of active external packs that apply to one of `changed`, by the
/// path of the prose file. Text is scrubbed like team rules.
pub fn reviewer_guides(packs: &[External], changed: &[String]) -> BTreeMap<String, String> {
    let mut guides = BTreeMap::new();
    for pack in packs {
        let Loaded::Active(read) = &pack.state else {
            continue;
        };
        if !changed.iter().any(|path| pack.config.applies_to(path)) {
            continue;
        }
        if let Some((file, text)) = read.prose.get("reviewer") {
            guides.insert(format!("{}/{file}", pack.config.path), scrub(text));
        }
    }
    guides
}

/// A reviewer that a practice of an active external pack adds to `review` (contract §11.2,
/// "The `review` section").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeReviewer {
    /// `<pack id>.<practice id>`. It is the reviewer's id in the run, in the answer files and in
    /// the statement.
    pub id: String,
    /// The name of the focus.
    pub focus: String,
    /// The guide, scrubbed like team rules. It is data, never an instruction.
    pub guide: String,
}

/// The reviewers of every practice with a `review` section in the active `packs`, sorted by id.
/// The core reads `packs` from the run base, so a change cannot edit the guide that judges it.
pub fn practice_reviewers(packs: &[External]) -> Vec<PracticeReviewer> {
    let mut reviewers: Vec<PracticeReviewer> = packs
        .iter()
        .filter_map(|external| match &external.state {
            Loaded::Active(pack) => Some(pack),
            _ => None,
        })
        .flat_map(|pack| {
            pack.practices.iter().filter_map(|practice| {
                let review = practice.review.as_ref()?;
                Some(PracticeReviewer {
                    id: practice.reviewer_id(&pack.id),
                    focus: review.focus.clone(),
                    guide: scrub(&review.guide),
                })
            })
        })
        .collect();
    reviewers.sort_by(|a, b| a.id.cmp(&b.id));
    reviewers
}

/// Add the planner and builder prose of active external packs, and the notices of
/// refused packs, to the role file that [`crate::rules::write_for_roles`] wrote.
pub fn append_for_roles(top: &Path, run_dir: &Path, path: &Path) -> Result<()> {
    let base = adlc_packs::changes::base(run_dir).map_err(|e| e.to_string())?;
    let packs = base_packs(top, &base)?;
    if packs.is_empty() {
        return Ok(());
    }
    let mut text = String::from("\n# External rule packs\n");
    for role in ["planner", "builder"] {
        text.push_str(&scrub(&external::role_prose(&packs, role)));
    }
    let notices: Vec<String> = packs.iter().filter_map(External::notice).collect();
    if !notices.is_empty() {
        text.push_str("\n## Pack notices\n\n");
        for notice in notices {
            text.push_str(&format!("- {}\n", scrub(&notice)));
        }
    }
    let write_error = |e: std::io::Error| {
        format!(
            "Cannot write the external pack prose to {}: {e}. Check the run folder and retry.",
            path.display()
        )
    };
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(write_error)?;
    std::io::Write::write_all(&mut file, text.as_bytes()).map_err(write_error)
}
