//! The integration tests of adlc-ticket, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

mod approval;
mod approval_retractions;
mod decision_links;
mod existing_work;
mod missing_plan_files;
mod program_words;
mod readability;
mod recommended;
mod run_fields;
mod schema;
mod spec;
