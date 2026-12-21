//! The runner of the adlc-next conformance suite. Test-only; never published.
//!
//! The suite is the executable form of [`docs/contract.md`]. Its data lives in
//! `conformance/` at the repository root; see `conformance/README.md`. This
//! crate loads the vectors, checks their shape, and drives the `adlc-next`
//! binary that `ADLC_NEXT_BIN` names. The tests are in `tests/`.
//!
//! [`docs/contract.md`]: ../../docs/contract.md

pub mod claude_code;
pub mod core;
pub mod fixture;
pub mod glob;
pub mod model_stub;
pub mod mutator;
pub mod path_fixture;
pub mod schema;
pub mod shim;
pub mod terminal;
pub mod test_env;
pub mod test_paths;
pub mod vectors;

// The registry is data; schema validation and every runner share its generated constant.
include!(concat!(env!("OUT_DIR"), "/test_repo_packs.rs"));
