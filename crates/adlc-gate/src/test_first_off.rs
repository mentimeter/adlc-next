//! A `test-first` that passed with test-first off (contract §10, "Test-first off"). No failing
//! test came first, so the run must change a test, and the trusted base must not force
//! test-first on.

/// The settings that can turn test-first off: the owner's words for the run, the personal
/// setting, the repository setting or the default. An eval run keeps it on.
pub const SOURCES: &[&str] = &["run", "personal", "repository", "default"];

/// Where the trusted base forces test-first on, if it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    /// Neither the base config nor the organisation policy sets `testFirst.mode`.
    NotForced,
    /// The base config or the organisation policy sets `testFirst.mode` to `off`.
    Off,
    /// The base config sets `testFirst.mode` to `on`.
    Config,
    /// The organisation policy locks `testFirst.mode` to `on`.
    Policy,
    /// The base config or the policy lock holds an invalid value: the error text.
    Invalid(String),
}

/// What the gate knows about a `test-first` statement whose `no-test-proof` kind is `off`.
#[derive(Clone, Debug)]
pub struct Facts {
    /// The statement has the required signature.
    pub signed: bool,
    /// The statement's actor is the run.
    pub actor_run: bool,
    /// The statement is an eval statement.
    pub eval: bool,
    /// The `source` of the `no-test-proof` record, if it has one.
    pub source: Option<String>,
    pub base: Base,
    /// The run has `behavior-change`.
    pub behavior_change: bool,
    /// The diff from the run base to the head changes a test.
    pub changed_test: bool,
}

pub const INVALID: &str = "The test-first-off evidence, actor or signature is invalid. Publish the original signed statement and evidence, then retry verify.";
pub const NOT_OFF_AT_BASE: &str = "The no-test-proof evidence says the repository turned test-first off, but the trusted base does not set testFirst.mode to \"off\"; start a new run with test-first on, or set testFirst.mode to \"off\" on the base branch.";
pub const NO_CHANGED_TEST: &str = "No changed test in this run. Test-first was off, so the run must change a test; write tests for the change in the run, then certify again.";

/// The finding for `facts`, or `None` when the gate accepts the statement. The first problem
/// wins.
pub fn problem(facts: &Facts) -> Option<String> {
    let known = facts
        .source
        .as_deref()
        .is_some_and(|source| SOURCES.contains(&source));
    if !facts.signed || !facts.actor_run || facts.eval || !known {
        return Some(INVALID.into());
    }
    let source = match &facts.base {
        Base::NotForced | Base::Off => None,
        Base::Config => Some("config"),
        Base::Policy => Some("policy"),
        Base::Invalid(error) => return Some(error.clone()),
    };
    if let Some(source) = source {
        return Some(format!(
            "The no-test-proof evidence says test-first was off, but the trusted base {source} sets testFirst.mode to \"on\"; start a new run with test-first on, or change testFirst.mode on the base branch."
        ));
    }
    // Only the trusted base can say that the repository turned test-first off.
    if facts.source.as_deref() == Some("repository") && facts.base != Base::Off {
        return Some(NOT_OFF_AT_BASE.into());
    }
    (facts.behavior_change && !facts.changed_test).then(|| NO_CHANGED_TEST.into())
}
