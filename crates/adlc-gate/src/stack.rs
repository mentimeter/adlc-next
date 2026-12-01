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
