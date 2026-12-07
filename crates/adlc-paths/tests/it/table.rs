//! Helpers for table tests of guard decisions. Each row has a short name, so a
//! failure says which case broke. Every row runs, and the test reports all the
//! rows that failed together.

use adlc_paths::decide::Decision;
use std::fmt::Display;

/// The decision that a row expects.
#[derive(Clone, Copy, Debug)]
pub enum Want {
    Allow,
    /// A denial with a reason and a next action. The reason holds every text
    /// in `reason` and the next action holds every text in `next`.
    Deny {
        reason: &'static [&'static str],
        next: &'static [&'static str],
    },
}

/// Any denial with a reason and a next action.
pub const DENY: Want = Want::Deny {
    reason: &[],
    next: &[],
};

/// A denial whose reason holds every text.
pub const fn reason(texts: &'static [&'static str]) -> Want {
    Want::Deny {
        reason: texts,
        next: &[],
    }
}

/// A denial whose next action holds every text.
pub const fn next(texts: &'static [&'static str]) -> Want {
    Want::Deny {
        reason: &[],
        next: texts,
    }
}

/// Compares one decision with what its row expects, and records a failure.
pub fn expect(failures: &mut Vec<String>, name: impl Display, got: Decision, want: Want) {
    let ok = match (&got, want) {
        (Decision::Allow, Want::Allow) => true,
        (Decision::Deny { reason, next }, Want::Deny { reason: r, next: n }) => {
            !reason.is_empty()
                && !next.is_empty()
                && r.iter().all(|text| reason.contains(text))
                && n.iter().all(|text| next.contains(text))
        }
        _ => false,
    };
    if !ok {
        failures.push(format!("{name}: expected {want:?}, got {got:?}"));
    }
}

/// Fails the test with every recorded failure.
pub fn report(failures: Vec<String>) {
    assert!(
        failures.is_empty(),
        "{} rows failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
