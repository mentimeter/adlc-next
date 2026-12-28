//! The command-line and adapter integration tests, built as one test binary.
//! Each module holds the tests of one test file. A test's full name is `<module>::<test>`.

// Shared fixtures, each loaded once. A test module uses one as `crate::<name>`.
pub use adlc_conformance::pull_server;
pub use adlc_conformance::repo as fixture;
#[path = "../support/notifier.rs"]
mod notifier;
#[path = "../support/mod.rs"]
mod support;
pub use adlc_conformance::template;

mod adapter_ops;
mod artifacts_command;
mod claude_chat_approval;
mod claude_code_hook;
mod claude_code_lifecycle;
mod claude_code_mcp_protocol;
mod claude_code_setup;
mod cli;
mod completion;
mod doctor;
mod doctor_checks;
mod doctor_runs;
mod feedback;
mod gate_cli;
mod init;
mod openchamber_extension;
mod opencode_adapter;
mod opencode_lifecycle;
mod repo_config;
mod settings;
mod test_environment;
mod test_scopes;
