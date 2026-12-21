//! Exempt paths: a pull request whose every changed path matches `gate.exemptPaths` of the
//! trusted base needs no run (contract §10, "Exempt paths"). Every check fails closed to the
//! normal rules.
use crate::{git, policy::BasePolicy};
use adlc_signals::{Diff, SignalId};
use std::collections::BTreeSet;

/// Signals that always keep the normal rules, whatever the paths.
const BLOCKING: [SignalId; 5] = [
    SignalId::TrustRootChange,
    SignalId::InstructionChange,
    SignalId::GatePolicyChange,
    SignalId::OwnershipChange,
    SignalId::SensitiveCode,
];

/// The result of the exempt path rule.
pub(crate) enum Outcome {
    /// The rule does not apply: no list, or a changed path is not exempt.
    Skipped,
    /// Every changed path is exempt and the diff raises no blocking signal.
    Passed,
    /// Every changed path matches a glob, but a check failed. The normal rules apply.
    NotApplied(String),
}

fn exempt(policy: &BasePolicy, path: &str) -> bool {
    policy
        .exempt_paths
        .iter()
        .any(|glob| adlc_paths::glob::matches(glob, path))
}

/// The paths that a change names: its path, and the old path of a rename.
fn paths(diff: &Diff) -> Vec<&str> {
    diff.files
        .iter()
        .flat_map(|file| std::iter::once(file.path.as_str()).chain(file.status.renamed_from()))
        .collect()
}

pub(crate) fn check(view: &git::View, diff: &Diff, policy: &BasePolicy) -> Outcome {
    let paths = paths(diff);
    if policy.exempt_paths.is_empty()
        || paths.is_empty()
        || !paths.iter().all(|path| exempt(policy, path))
    {
        return Outcome::Skipped;
    }
    if let Some(path) = paths.iter().find(|path| {
        path.split('/').any(|part| part == ".adlc") && !adlc_signals::living_spec(path)
    }) {
        return Outcome::NotApplied(format!(
            "the path {} is adlc-next data or configuration",
            crate::report::name(path)
        ));
    }
    let signals = crate::checks::diff_signals(view, diff, policy, &|_| false);
    let blocking: BTreeSet<&str> = signals
        .iter()
        .map(|signal| signal.id)
        .filter(|id| BLOCKING.contains(id))
        .map(SignalId::as_str)
        .collect();
    if !blocking.is_empty() {
        return Outcome::NotApplied(format!(
            "the diff raises {}",
            blocking
                .iter()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Outcome::Passed
}
