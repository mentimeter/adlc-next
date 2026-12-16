//! The integration tests of adlc-review, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
#[path = "../support/mod.rs"]
mod support;

mod binary_files;
mod choice;
mod duplicates;
mod external_packs;
mod harness;
mod hostile_config;
mod model_fallback;
mod pack_policy;
mod pre_review;
mod provenance;
mod review_eval;
mod reviewer_fallback;
mod round;
mod scrub;
mod second_opinion;
mod team_rules;
