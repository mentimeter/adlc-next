//! The manual rule checks that a change needs, for the owner (contract §7.2, "Packet
//! field: `manualChecks`").
//!
//! A `manual` rule of an active external pack applies when the pack applies to a path of
//! the plan's change list or to a path that the run changed. The plan-approval packet lists
//! each one. A packet for the owner after the plan lists the rules that only the run's
//! changes made active. The list is never part of the signed plan text.
use crate::{git::Repo, state::RunState};
use adlc_packs::external::{External, Loaded, ManualCheck};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The run folders and other core files. Their paths never make a rule active. The living
/// specs under `.adlc/specs/` are documents: their paths can.
const CORE_FILES: &str = ".adlc/";

/// The manual checks of the active packs in `packs` that apply to a `planned` entry (a path
/// or a glob of the plan's change list) or to a `changed` path, sorted by rule id.
pub fn select(packs: &[External], planned: &[String], changed: &[String]) -> Vec<ManualCheck> {
    let mut checks = BTreeSet::new();
    for external in packs {
        let Loaded::Active(pack) = &external.state else {
            continue;
        };
        let plans = planned.iter().any(|entry| {
            external
                .config
                .paths
                .iter()
                .any(|pattern| crate::human_gates::may_overlap(pattern, entry))
        });
        let changes = changed
            .iter()
            .filter(|path| !path.starts_with(CORE_FILES) || adlc_signals::living_spec(path))
            .any(|path| external.config.applies_to(path));
        if plans || changes {
            checks.extend(pack.manual_checks());
        }
    }
    checks.into_iter().collect()
}

/// The checks that `changed` adds to those of the plan's change list alone.
pub fn added_after_plan(
    packs: &[External],
    planned: &[String],
    changed: &[String],
) -> Vec<ManualCheck> {
    let planned_only: BTreeSet<_> = select(packs, planned, &[]).into_iter().collect();
    select(packs, planned, changed)
        .into_iter()
        .filter(|check| !planned_only.contains(check))
        .collect()
}

/// The `manualChecks` field and the instruction sentence of a packet, or `None` when no
/// manual rule applies. At `plan-approval`, it lists every check. Later, it lists only the
/// checks that the run's changes added. A base that cannot be read lists nothing: the
/// review and the pull request still name the rules.
pub(crate) fn packet(repo: &Repo, st: &RunState, at_approval: bool) -> Option<(Value, String)> {
    let base = crate::signals::trusted_run_base(repo, st).ok()??;
    let packs = adlc_review::external::base_packs(&repo.top, &base).ok()?;
    if !packs
        .iter()
        .any(|pack| matches!(pack.state, Loaded::Active(_)))
    {
        return None;
    }
    let planned = crate::human_gates::planned_paths(repo, st);
    let changed: Vec<String> = adlc_signals::diff_between(&repo.top, &base, "HEAD")
        .ok()?
        .files
        .into_iter()
        .map(|file| file.path)
        .collect();
    let checks = if at_approval {
        select(&packs, &planned, &changed)
    } else {
        added_after_plan(&packs, &planned, &changed)
    };
    if checks.is_empty() {
        return None;
    }
    let checks: Vec<ManualCheck> = checks
        .into_iter()
        .map(|check| ManualCheck {
            check: adlc_review::scrub::scrub(&check.check),
            ..check
        })
        .collect();
    let lines: Vec<String> = checks
        .iter()
        .map(|check| format!("`{}`: {}", check.rule, check.check))
        .collect();
    let field: Vec<Value> = checks
        .iter()
        .map(|check| json!({"rule": check.rule, "check": check.check}))
        .collect();
    let text = if at_approval {
        format!(
            " After the approval request, show the owner this separate list under the heading \"Manual checks\". The plan's paths make these manual rules apply, so a person checks them before the pull request is ready. The list is not part of the plan that the owner signs: {}.",
            lines.join("; ")
        )
    } else {
        format!(
            " Also tell the owner, under the heading \"Manual checks\", that the run's changes made these manual rules apply since the plan, so a person checks them before the pull request is ready: {}.",
            lines.join("; ")
        )
    };
    Some((json!(field), text))
}
