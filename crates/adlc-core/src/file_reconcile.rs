//! The proof files of a practice against its approved records (contract §11.2, "Files and the
//! inventory").
//!
//! `build` runs this after its own checks pass, and again for every build after review, so a
//! fixer's change is checked too. The `measure` step runs it before it measures. The records
//! are read again at the moment of use and compared with the approved section (§4, "Practice
//! sections").
use crate::{practice_records, refusal::Refusal, steps::CheckCtx};
use adlc_packs::reconcile::{self, Record};

const MOST_SHOWN: usize = 8;

/// The first problem of the changed files, or `None` when each practice that has `files` and
/// approved records agrees with them. The text names the practice and each problem.
pub(crate) fn check(ctx: &CheckCtx) -> Result<Option<(String, String)>, Refusal> {
    let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
    let base = crate::signals::recorded_run_base(ctx.top, ctx.state_dir, st.signal_base.as_ref())?;
    let active = practice_records::active(ctx.top, ctx.state_dir, base.as_deref())?;
    if !active.iter().any(|practice| practice.files.is_some()) {
        return Ok(None);
    }
    let checked =
        practice_records::read_approved(ctx.top, ctx.folder, ctx.state_dir, base.as_deref())
            .map_err(crate::planning::problems)?;
    let base_commit = match base.as_deref() {
        Some(base) => base.to_owned(),
        None => adlc_packs::changes::empty_tree(ctx.top).map_err(refusal)?,
    };
    let mut text = Vec::new();
    for done in &checked {
        let Some(files) = &done.practice.files else {
            continue;
        };
        let changed = reconcile::changed_files(ctx.top, &base_commit, "HEAD").map_err(refusal)?;
        let inventories = match &files.inventory {
            Some(command) => Some(
                reconcile::run_inventory(ctx.top, &base_commit, command, &files.pack_dir)
                    .map_err(refusal)?,
            ),
            None => None,
        };
        let records: Vec<Record> = done
            .records
            .iter()
            .map(|record| Record {
                id: record.id.clone(),
                action: record.action.clone(),
                target: record.target.clone(),
                path: record.path.clone(),
            })
            .collect();
        let problems = reconcile::reconcile(
            files,
            &records,
            &changed,
            inventories.as_ref().map(|(base, head)| (base, head)),
        );
        if problems.is_empty() {
            continue;
        }
        let more = problems.len().saturating_sub(MOST_SHOWN);
        let mut lines: Vec<String> = problems.into_iter().take(MOST_SHOWN).collect();
        if more > 0 {
            lines.push(format!("{more} more."));
        }
        text.push(format!(
            "The proof files of practice `{}` do not match its approved records:\n- {}",
            done.practice.id,
            lines.join("\n- ")
        ));
    }
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some((
        text.join("\n"),
        "Bring the files in line with the approved records, commit, then call done. The plan is approved, so a record cannot change here. When the plan must change, call done with `reason` that says which record to add or change, and the core asks the owner.".into(),
    )))
}

fn refusal(error: adlc_packs::PackError) -> Refusal {
    Refusal::new("not-ready", error.message, error.next)
}
