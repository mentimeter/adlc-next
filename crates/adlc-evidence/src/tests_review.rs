//! The signed result of the `tests` reviewer for the preserved-behaviour route
//! (contract §6, "`base-proof`").
use serde::{Deserialize, Serialize};

/// The evidence name of the `tests` reviewer's preserved-behaviour result.
pub const TESTS_REVIEW_EVIDENCE: &str = "tests-review";
/// The schema of [`TESTS_REVIEW_EVIDENCE`].
pub const TESTS_REVIEW_SCHEMA: &str = "adlc.tests-review/1";

/// One named behaviour that the approved plan says the change must keep, and the `tests`
/// reviewer's verdict on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreservedBehaviour {
    pub behaviour: String,
    pub preserved: bool,
}

/// The `tests` reviewer's signed result for the preserved-behaviour route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TestsReview {
    pub schema: String,
    pub behaviours: Vec<PreservedBehaviour>,
    pub test_weakened: bool,
}
