//! The review state machine. Only explicit `advance` calls perform work.
use crate::{
    Result,
    findings::{Finding, Severity},
    packet::Packet,
    run::{self, Status},
    state::{self, Phase, State},
    verify::{self, Verdict},
};
use adlc_models::{ModelsConfig, Provider};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Review,
    SecondOpinion,
}
pub fn advance_kind(ctx: &Context, _kind: Kind) -> Result<Action> {
    advance(ctx)
}
pub fn dispatch_kind(dir: &Path, _kind: Kind) -> Result<Option<Handoff>> {
    dispatch(dir)
}
pub fn terminal_kind(dir: &Path, _kind: Kind) -> Result<Option<Terminal>> {
    terminal(dir)
}

pub struct Context<'a> {
    pub top: &'a Path,
    pub run_dir: &'a Path,
    pub run: &'a str,
    pub base: &'a str,
    pub reviewers: Vec<String>,
    pub may_write: Vec<String>,
    pub frozen: Vec<String>,
    pub signals: Vec<String>,
    pub config: &'a ModelsConfig,
    pub provider: Option<&'a dyn Provider>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Pass,
    Continue,
    Owner(String),
    NotRun,
    Failed,
}
/// Review facts only. The core binds these to HEAD and signs the statement.
pub struct Terminal {
    pub result: adlc_evidence::StepResult,
    pub reviewers: Vec<adlc_evidence::Reviewer>,
    pub evidence: Vec<adlc_evidence::EvidenceRef>,
    pub missing_capabilities: Vec<String>,
    pub reviewed_tree: String,
    pub notice: Option<String>,
}
pub struct Handoff {
    pub role: &'static str,
    pub brief: String,
}
pub fn dispatch(dir: &Path) -> Result<Option<Handoff>> {
    let Some(state) = state::load(dir)? else {
        return Ok(None);
    };
    let (role, brief) = match state.phase {
        Phase::Verifying => ("verifier", verify::BRIEF),
        Phase::Fixing => ("fixer", crate::fix::BRIEF),
        _ => return Ok(None),
    };
    Ok(Some(Handoff {
        role,
        brief: format!(
            "{brief}\nRead findings from `{}`. Write verifier output to `.adlc/changes/{{run}}/review-verdicts.json`, not the core state folder.",
            dir.join("review-findings.json").display()
        ),
    }))
}
pub fn may_write(dir: &Path, run: &str) -> Result<Vec<String>> {
    Ok(match state::load(dir)? {
        Some(state) if state.phase == Phase::Fixing => state.may_write,
        Some(state) if state.phase == Phase::Verifying => {
            vec![format!(".adlc/changes/{run}/review-verdicts.json")]
        }
        _ => vec![],
    })
}
fn verdict_file(ctx: &Context) -> PathBuf {
    ctx.top
        .join(format!(".adlc/changes/{}/review-verdicts.json", ctx.run))
}
pub fn advance(ctx: &Context) -> Result<Action> {
    let mut state = match state::load(ctx.run_dir)? {
        Some(state) => state,
        None => {
            let tree = crate::snapshot::tree(ctx.top)?;
            let chosen =
                crate::choose::choose(ctx.top, ctx.base, &tree, &ctx.reviewers, &ctx.signals)?;
            State {
                schema: "adlc.review/1".into(),
                round: 1,
                limit: crate::config::rounds(ctx.top)?,
                phase: Phase::Reviewing,
                from: ctx.base.into(),
                to: tree.clone(),
                documents_from: tree,
                snapshot_commit: None,
                reviewers: chosen.iter().map(|c| c.reviewer.clone()).collect(),
                chosen,
                may_write: ctx.may_write.clone(),
                frozen: ctx.frozen.clone(),
                results: vec![],
                history: vec![],
                verdicts: vec![],
                follow_ups: vec![],
                confirmed: vec![],
                evidence: vec![],
                statement_written: false,
                owner_reason: None,
            }
        }
    };
    // New mandatory freezes can strengthen a saved run, never widen its writes.
    for path in &ctx.frozen {
        if !state.frozen.contains(path) {
            state.frozen.push(path.clone());
        }
    }
    let action = match state.phase {
        Phase::Passed => {
            if crate::snapshot::tree(ctx.top)? != state.to {
                return Err("The change moved after review passed. Restore the reviewed tree, then call done; otherwise ask the owner to stop this run and start a new one.".into());
            }
            Action::Pass
        }
        Phase::NotRun => Action::NotRun,
        Phase::Owner => Action::Owner(
            state
                .owner_reason
                .clone()
                .unwrap_or_else(|| "Review needs an owner decision.".into()),
        ),
        Phase::Reviewing => review(ctx, &mut state)?,
        Phase::Verifying => verify(ctx, &mut state)?,
        Phase::Fixing => fix(ctx, &mut state)?,
    };
    state::write(ctx.run_dir, "review-follow-ups.json", &state.follow_ups)?;
    // Reviewer threads never write state: one update after all joins and checks.
    state::save(ctx.run_dir, &state)?;
    Ok(action)
}
fn review(ctx: &Context, state: &mut State) -> Result<Action> {
    let Some(provider) = ctx.provider else {
        state.phase = Phase::NotRun;
        return Ok(Action::NotRun);
    };
    if crate::snapshot::tree(ctx.top)? != state.to {
        return Err("The change moved during review. Restore the reviewed tree, then call done; otherwise ask the owner to stop this run and start a new one.".into());
    }
    let packet = Packet::between(
        ctx.top,
        ctx.base,
        &state.from,
        &state.to,
        ctx.run,
        state.round,
        &state.documents_from,
    )?;
    // Oversized packets are a preparation error, not a reviewer to retry.
    let manifest = packet.manifest()?;
    pin_snapshot(ctx, state, &packet.to)?;
    add_evidence(
        state,
        adlc_evidence::put_evidence(
            ctx.top,
            ctx.run,
            adlc_evidence::EvidenceKind::ReviewPacket,
            manifest.to_string().as_bytes(),
        )
        .map_err(|e| e.to_string())?,
    );
    let ids = state
        .reviewers
        .iter()
        .filter(|id| {
            !state
                .results
                .iter()
                .any(|r| &r.id == *id && matches!(r.status, Status::Passed))
        })
        .cloned()
        .collect::<Vec<_>>();
    let results = run::run_reviewers(provider, ctx.config, &packet, &ids, ctx.run_dir)?;
    for result in results {
        state.results.retain(|r| r.id != result.id);
        state.results.push(result);
    }
    state.results.sort_by(|a, b| a.id.cmp(&b.id));
    if crate::snapshot::tree(ctx.top)? != state.to {
        return owner(
            ctx,
            state,
            "The change moved while reviewers ran. Ask the owner to stop this run and start a new one; the saved answers apply only to the earlier packet.",
        );
    }
    // Persist normalized, scrubbed answers only. Never archive arbitrary reply data
    // that could echo the packet's diff (including invalid replies).
    let answer = json!({"round":state.round,"reviewers":state.results});
    add_evidence(
        state,
        adlc_evidence::put_evidence(
            ctx.top,
            ctx.run,
            adlc_evidence::EvidenceKind::ReviewerAnswer,
            answer.to_string().as_bytes(),
        )
        .map_err(|e| e.to_string())?,
    );
    if state
        .results
        .iter()
        .any(|r| matches!(r.status, Status::Failed))
    {
        return Ok(Action::Failed);
    }
    let findings = state
        .results
        .iter()
        .flat_map(|r| &r.findings)
        .cloned()
        .collect::<Vec<_>>();
    state.follow_ups.extend(
        findings
            .iter()
            .filter(|f| f.severity == Severity::Low)
            .cloned(),
    );
    let findings = findings
        .into_iter()
        .filter(|f| f.severity >= Severity::Medium)
        .collect::<Vec<_>>();
    if findings.is_empty() {
        state.phase = Phase::Passed;
        return Ok(Action::Pass);
    }
    state::write(ctx.run_dir, "review-findings.json", &findings)?;
    // A verdict reply may already be committed. Leave it untouched: strict
    // round-scoped finding ids reject stale verdicts until the verifier replaces
    // and commits its reply. Checks must never dirty the worktree themselves.
    state.to = crate::snapshot::tree(ctx.top)?;
    state.phase = Phase::Verifying;
    Ok(Action::Continue)
}
fn verify(ctx: &Context, state: &mut State) -> Result<Action> {
    let after = crate::snapshot::tree(ctx.top)?;
    let response_path = format!(".adlc/changes/{}/review-verdicts.json", ctx.run);
    if crate::snapshot::paths(ctx.top, &state.to, &after)?
        .iter()
        .any(|path| path != &response_path)
    {
        return Err("Verifier changed files outside its reply. Restore the code and write only review-verdicts.json, then call done.".into());
    }
    let bytes = std::fs::read(verdict_file(ctx)).map_err(|_| "Verifier output is missing. Dispatch the verifier to write review-verdicts.json, then call done.".to_string())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| "Invalid verifier JSON. Rewrite review-verdicts.json with strict verdicts and retry done.".to_string())?;
    let findings: Vec<Finding> = state
        .results
        .iter()
        .flat_map(|r| &r.findings)
        .filter(|f| f.severity >= Severity::Medium)
        .cloned()
        .collect();
    let mut decisions = verify::parse_verdicts(&value, &findings)?;
    for decision in &mut decisions {
        decision.reason = crate::scrub::evidence_text(&decision.reason);
    }
    state.confirmed = findings
        .iter()
        .filter(|f| {
            decisions
                .iter()
                .any(|d| d.id == f.id && d.verdict == Verdict::Confirmed)
        })
        .cloned()
        .collect();
    let dismissed_high = findings.iter().any(|f| {
        f.severity >= Severity::High
            && decisions
                .iter()
                .any(|d| d.id == f.id && d.verdict == Verdict::Dismissed)
    });
    state.verdicts.extend(decisions);
    add_evidence(
        state,
        adlc_evidence::put_evidence(
            ctx.top,
            ctx.run,
            adlc_evidence::EvidenceKind::ReviewerAnswer,
            json!({"round":state.round,"verdicts":state.verdicts})
                .to_string()
                .as_bytes(),
        )
        .map_err(|e| e.to_string())?,
    );
    if dismissed_high {
        return owner(
            ctx,
            state,
            "A verifier dismissed a high or critical finding. Ask the owner to inspect the finding and verdict before continuing.",
        );
    }
    if state.confirmed.is_empty() {
        state.to = after.clone();
        state.phase = Phase::Passed;
        pin_snapshot(ctx, state, &after)?;
        return Ok(Action::Pass);
    }
    state::write(ctx.run_dir, "review-findings.json", &state.confirmed)?;
    state.to = after;
    let tree = state.to.clone();
    pin_snapshot(ctx, state, &tree)?;
    state.phase = Phase::Fixing;
    Ok(Action::Continue)
}
fn fix(ctx: &Context, state: &mut State) -> Result<Action> {
    // Saved permissions cannot widen when the repository changes during a fix.
    let after = crate::fix::check_fix(ctx.top, &state.to, &state.may_write, &state.frozen)?;
    if after == state.to {
        return Err(
            "The fixer made no change. Fix the confirmed findings inside mayWrite, then call done."
                .into(),
        );
    }
    if state.round >= state.limit {
        state.to = after;
        return owner(
            ctx,
            state,
            "Review reached the configured rounds limit after the last fix. Ask the owner to inspect the final fix before continuing.",
        );
    }
    state.from = state.to.clone();
    state.to = after;
    state.round += 1;
    state.reviewers = state
        .confirmed
        .iter()
        .map(|f| f.reviewer.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    state.history.append(&mut state.results);
    state.phase = Phase::Reviewing;
    review(ctx, state)
}
fn owner(ctx: &Context, state: &mut State, reason: &str) -> Result<Action> {
    state.phase = Phase::Owner;
    state.owner_reason = Some(reason.into());
    let tree = state.to.clone();
    pin_snapshot(ctx, state, &tree)?;
    Ok(Action::Owner(reason.into()))
}
fn add_evidence(state: &mut State, evidence: adlc_evidence::EvidenceRef) {
    if !state.evidence.contains(&evidence) {
        state.evidence.push(evidence);
    }
}
pub fn terminal(run_dir: &Path) -> Result<Option<Terminal>> {
    let Some(state) = state::load(run_dir)? else {
        return Ok(None);
    };
    let result = match state.phase {
        Phase::Passed => adlc_evidence::StepResult::Pass,
        Phase::Owner => adlc_evidence::StepResult::NeedsAttention,
        Phase::NotRun => adlc_evidence::StepResult::NotRun { reason: "No reviewer provider key. Set AI_GATEWAY_API_KEY; ask the owner to stop this run and start a new one.".into() },
        _ => return Ok(None),
    };
    let all = state
        .history
        .iter()
        .chain(&state.results)
        .collect::<Vec<_>>();
    let ids = all.iter().map(|r| r.id.clone()).collect::<BTreeSet<_>>();
    let reviewers = ids
        .into_iter()
        .map(|id| {
            let findings = all
                .iter()
                .filter(|r| r.id == id)
                .flat_map(|r| &r.findings)
                .collect::<Vec<_>>();
            let count = |verdict| {
                findings
                    .iter()
                    .filter(|f| {
                        state
                            .verdicts
                            .iter()
                            .any(|d| d.id == f.id && d.verdict == verdict)
                    })
                    .count() as u32
            };
            adlc_evidence::Reviewer {
                model: all.iter().rev().find(|r| r.id == id).unwrap().model.clone(),
                confirmed: count(Verdict::Confirmed),
                dismissed: count(Verdict::Dismissed),
                needs_person: findings
                    .iter()
                    .filter(|f| {
                        f.severity >= Severity::High
                            && state
                                .verdicts
                                .iter()
                                .any(|d| d.id == f.id && d.verdict == Verdict::Dismissed)
                    })
                    .count() as u32,
                id,
            }
        })
        .collect();
    let missing_capabilities = if all.iter().any(|r| r.same_family) {
        vec!["reviewer-other-family".into()]
    } else {
        vec![]
    };
    Ok(Some(Terminal {
        result,
        reviewers,
        evidence: state.evidence,
        missing_capabilities,
        reviewed_tree: state.to,
        notice: state.owner_reason,
    }))
}

/// Keep packet trees and fixer baselines reachable after garbage collection.
/// A local retention ref keeps the chain even when closing a run moves the
/// reviewed ref to the branch head. Evidence still contains no diff.
fn pin_snapshot(ctx: &Context, state: &mut State, tree: &str) -> Result<String> {
    if ctx.run.is_empty()
        || !ctx
            .run
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err("The ticket is not a safe ref component. Use the ticket id returned by start, then retry done.".into());
    }
    if let Some(commit) = &state.snapshot_commit {
        let previous_tree =
            crate::snapshot::text(ctx.top, &["rev-parse", &format!("{commit}^{{tree}}")])?;
        if previous_tree.trim() == tree {
            return Ok(commit.clone());
        }
    }
    let mut command = crate::snapshot::command(ctx.top);
    command.args([
        "-c",
        "commit.gpgsign=false",
        "commit-tree",
        tree,
        "-m",
        "Review snapshot",
    ]);
    if let Some(parent) = &state.snapshot_commit {
        command.args(["-p", parent]);
    } else if crate::snapshot::text(ctx.top, &["cat-file", "-t", ctx.base])?.trim() == "commit" {
        command.args(["-p", ctx.base]);
    }
    let commit = String::from_utf8(crate::snapshot::output(&mut command)?)
        .map_err(|_| "Cannot read snapshot commit. Check git and retry done.".to_string())?;
    let commit = commit.trim().to_string();
    // Proposed: retain intermediate packet trees independently of the closing
    // certificate's reviewed ref. Only the core pins the final reviewed HEAD;
    // publishing synthetic snapshot commits there would make that push diverge.
    // Publication of this local retention ref is not implicit.
    crate::snapshot::output(crate::snapshot::command(ctx.top).args([
        "update-ref",
        &format!("refs/adlc/review-snapshots/{}", ctx.run),
        &commit,
    ]))?;
    state.snapshot_commit = Some(commit.clone());
    Ok(commit)
}
