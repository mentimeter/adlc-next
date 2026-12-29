//! Selects the run of a stacked pull request when the branch changes more than one ticket.
//!
//! The rules are in `docs/contract.md` §10, "Stacked pull requests".

/// One changed `ticket.json` in the pull request's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: String,
    /// `links.stack.parent`. For a merged ticket, the gate reads it from the base.
    pub parent: Option<String>,
    /// The same ticket path exists on the trusted base.
    pub merged: bool,
}

/// Why the gate cannot choose one run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Every changed ticket is already on the base.
    NoChild,
    /// More than one changed ticket is not on the base.
    SeveralChildren,
    /// The one unmerged ticket has no `links.stack.parent`.
    MissingParent,
    /// The parent link does not reach every merged ticket on the branch.
    WrongParent,
}

impl Refusal {
    /// The vector name of the refusal.
    pub fn name(self) -> &'static str {
        match self {
            Refusal::NoChild => "no-child",
            Refusal::SeveralChildren => "several-children",
            Refusal::MissingParent => "missing-parent",
            Refusal::WrongParent => "wrong-parent",
        }
    }
}

/// The run the gate judges, and the merged parent runs that the branch still carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stacked {
    pub child: String,
    /// Nearest parent first.
    pub merged: Vec<String>,
}

/// Chooses the child run from two or more changed tickets.
///
/// Exactly one ticket must be missing from the base. Its parent link, followed through
/// the merged tickets, must name every merged ticket on the branch and nothing else.
pub fn select(candidates: &[Candidate]) -> Result<Stacked, Refusal> {
    let open: Vec<_> = candidates.iter().filter(|c| !c.merged).collect();
    let child = match open.as_slice() {
        [] => return Err(Refusal::NoChild),
        [child] => *child,
        _ => return Err(Refusal::SeveralChildren),
    };
    let mut next = child.parent.as_deref().ok_or(Refusal::MissingParent)?;
    let mut chain: Vec<String> = Vec::new();
    loop {
        let Some(parent) = candidates.iter().find(|c| c.merged && c.id == next) else {
            return Err(Refusal::WrongParent);
        };
        if chain.contains(&parent.id) {
            return Err(Refusal::WrongParent);
        }
        chain.push(parent.id.clone());
        match parent.parent.as_deref() {
            Some(id) if candidates.iter().any(|c| c.id == id) => next = id,
            _ => break,
        }
    }
    if chain.len() != candidates.len() - 1 {
        return Err(Refusal::WrongParent);
    }
    Ok(Stacked {
        child: child.id.clone(),
        merged: chain,
    })
}

/// Facts about a run that started on a parent branch that was not merged yet. The ticket
/// records the parent branch and its tip in `links.stack` (contract §3, "The stack base").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParentFacts {
    /// The parent is a run (`links.stack.parent` names it), not a plain branch.
    pub run: bool,
    /// The parent run's ticket is on the base. Always false for a plain branch.
    pub ticket_on_base: bool,
    /// The parent's tip is an ancestor of the base: the parent merged with a merge commit.
    pub tip_on_base: bool,
    /// The base already holds the parent's changes, also after a squash merge.
    pub changes_on_base: bool,
    /// The parent's tip is an ancestor of the head: the branch still carries its commits.
    pub tip_on_head: bool,
    /// A `restack` rebase of the child's own commits stops on a conflict.
    pub conflict: bool,
}

impl ParentFacts {
    /// The parent's change is on the base.
    pub fn merged(&self) -> bool {
        self.tip_on_base || self.changes_on_base || (self.run && self.ticket_on_base)
    }
}

/// What the gate does with a pull request of a run that started on a parent branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateOutcome {
    /// The run's own commits are judged as for any pull request.
    Pass,
    /// The parent run's ticket is not on the base: the parent is not merged.
    ParentOpen,
    /// The branch still carries the parent's commits, and the base does not hold that tip.
    Restack,
}

impl GateOutcome {
    /// The vector name of the outcome.
    pub fn name(self) -> &'static str {
        match self {
            GateOutcome::Pass => "pass",
            GateOutcome::ParentOpen => "parent-open",
            GateOutcome::Restack => "restack",
        }
    }
}

/// The gate's rule for a run that started on a parent branch. The patch id check still runs:
/// a child whose diff holds more than its own commits has a different patch id.
pub fn gate_outcome(facts: &ParentFacts) -> GateOutcome {
    if facts.run && !facts.ticket_on_base {
        GateOutcome::ParentOpen
    } else if facts.tip_on_head && !facts.tip_on_base && !facts.changes_on_base {
        GateOutcome::Restack
    } else {
        GateOutcome::Pass
    }
}

/// What `restack` does with a run that started on a parent branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestackOutcome {
    /// The branch no longer carries the parent's commits: nothing to move.
    UpToDate,
    /// The parent's change is not on the default branch yet.
    ParentOpen,
    /// The rebase of the child's own commits conflicts: the certificate cannot carry.
    NewRound,
    /// The child's own commits now start at the tip of the default branch.
    Restacked,
}

impl RestackOutcome {
    /// The vector name of the outcome.
    pub fn name(self) -> &'static str {
        match self {
            RestackOutcome::UpToDate => "up-to-date",
            RestackOutcome::ParentOpen => "parent-open",
            RestackOutcome::NewRound => "new-round",
            RestackOutcome::Restacked => "restacked",
        }
    }
}

/// The rule of `restack`, where the base is the newest tip of origin's default branch.
pub fn restack_outcome(facts: &ParentFacts) -> RestackOutcome {
    if !facts.tip_on_head {
        RestackOutcome::UpToDate
    } else if !facts.merged() {
        RestackOutcome::ParentOpen
    } else if facts.conflict {
        RestackOutcome::NewRound
    } else {
        RestackOutcome::Restacked
    }
}

/// What the gate does with a run that started on a parent branch besides its finding:
/// the base of the range the gate judges for signals, patch ids and subjects.
pub(crate) struct ParentJudgment {
    /// The finding, or `None` when the gate judges the run as any other run.
    pub finding: Option<String>,
    /// The base of the head diff and its signals: the parent tip to judge `..head`, when the
    /// branch still carries the parent's commits, the tip is not on the base, and the base
    /// holds their changes. When the branch has also merged a main commit that already holds
    /// the parent's changes, that commit is the base so main's own changes stay out.
    pub judged_base: Option<String>,
    /// The parent tip the run's own commits start from, for the statement subjects the run
    /// certified against it.
    pub subject_base: Option<String>,
}

/// Whether the tree of `base` already holds the parent's change: a merge of `tip` into
/// `base` leaves the tree of `base` as it is, as `restack` checks.
fn changes_on_base(
    top: &std::path::Path,
    base: &str,
    tip: &str,
) -> Result<bool, adlc_evidence::Error> {
    let merged = match crate::git::run(top, &["merge-tree", "--write-tree", base, tip], &[]) {
        Ok(output) => output,
        Err(_) => return Ok(false),
    };
    let tree = String::from_utf8_lossy(&merged)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    if tree.is_empty() {
        return Ok(false);
    }
    let own = crate::git::text(top, &["rev-parse", &format!("{base}^{{tree}}")])?;
    Ok(own == tree)
}

/// The finding and judged base for a run that started on a parent branch. A ticket without
/// `links.stack.base` started on the default branch.
pub(crate) fn parent_finding(
    top: &std::path::Path,
    base: &str,
    head: &str,
    ticket: &serde_json::Value,
) -> Result<ParentJudgment, adlc_evidence::Error> {
    let stack = &ticket["links"]["stack"];
    let Some(original_tip) = stack["base"].as_str() else {
        return Ok(ParentJudgment {
            finding: None,
            judged_base: None,
            subject_base: None,
        });
    };
    let branch = stack["branch"].as_str().unwrap_or("the parent branch");
    let parent = stack["parent"].as_str();
    // A tip that this clone does not hold cannot be on the base or the head.
    let Ok(tip) = crate::git::resolve(top, original_tip) else {
        return Ok(ParentJudgment {
            finding: None,
            judged_base: None,
            subject_base: None,
        });
    };
    let ticket_on_base = match parent {
        Some(parent) => {
            let listed = crate::git::text(
                top,
                &["ls-tree", "--name-only", base, "--", ".adlc/changes/"],
            )?;
            let names: Vec<&str> = listed
                .lines()
                .filter_map(|line| line.strip_prefix(".adlc/changes/"))
                .collect();
            !adlc_evidence::run_folder::matches(parent, names).is_empty()
        }
        None => false,
    };
    let tip_on_base = crate::git::is_ancestor(top, &tip, base)?;
    let changes = if tip_on_base {
        true
    } else {
        changes_on_base(top, base, &tip)?
    };
    let tip_on_head = crate::git::is_ancestor(top, &tip, head)?;
    let facts = ParentFacts {
        run: parent.is_some(),
        ticket_on_base,
        tip_on_base,
        changes_on_base: changes,
        tip_on_head,
        conflict: false,
    };
    match gate_outcome(&facts) {
        GateOutcome::Pass => {
            let carried = tip_on_head && !tip_on_base && changes;
            let judged_base = if carried {
                let merge = crate::git::merge_base(top, base, head)?;
                let holds_parent = merge != tip && changes_on_base(top, &merge, &tip)?;
                Some(if holds_parent { merge } else { tip.clone() })
            } else {
                None
            };
            Ok(ParentJudgment {
                finding: None,
                judged_base,
                subject_base: carried.then_some(tip),
            })
        }
        GateOutcome::ParentOpen => Ok(ParentJudgment {
            finding: Some(format!(
                "The run started on the parent run {} of branch `{branch}`, and that run's ticket is not on the base; merge the parent pull request first, then run adlc-next restack on this branch.",
                crate::report::name(parent.unwrap_or_default())
            )),
            judged_base: None,
            subject_base: None,
        }),
        GateOutcome::Restack => Ok(ParentJudgment {
            finding: Some(format!(
                "The pull request still carries the commits of its parent branch `{branch}`; merge the parent pull request first, then run adlc-next restack on this branch."
            )),
            judged_base: None,
            subject_base: None,
        }),
    }
}
