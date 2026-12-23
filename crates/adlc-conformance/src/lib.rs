//! The runner of the adlc-next conformance suite. Test-only; never published.
//!
//! The suite is the executable form of [`docs/contract.md`]. Its data lives in
//! `conformance/` at the repository root; see `conformance/README.md`. This
//! crate loads the vectors, checks their shape, and drives the `adlc-next`
//! binary that `ADLC_NEXT_BIN` names. The tests are in `tests/`.
//!
//! [`docs/contract.md`]: ../../docs/contract.md

pub mod affected_tests_contract;
pub mod claude_code;
pub mod core;
pub mod fixture;
pub mod glob;
pub mod model_stub;
pub mod mutator;
pub mod planning_contract;
pub mod pull_server;
pub mod repo;
pub use adlc_schema as schema;
pub use adlc_schema::TEST_REPO_PACKS;
pub use adlc_schema::path_fixture;
pub mod shim;
pub mod template;
pub mod terminal;
pub mod test_env;
pub mod test_paths;
pub mod vectors;
