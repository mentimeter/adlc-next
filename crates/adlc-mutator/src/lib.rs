use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
mod generate;
pub mod grammar;
mod rules;
mod run;
pub mod substitute;
mod switched;
pub use switched::{Site, SwitchVars, Switched};
pub mod wasm;
pub use run::{Leftover, Pending, expected, pending, recover, run, run_reporting, save};

#[derive(Debug, Clone)]
pub struct MutatorError {
    pub message: String,
    pub next: String,
}
impl MutatorError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            next: "Fix the pack or restore the affected file, then repeat the request.".into(),
        }
    }
}
impl std::fmt::Display for MutatorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.message, self.next)
    }
}
impl std::error::Error for MutatorError {}
pub struct Grammar {
    pub name: String,
    pub files: Vec<String>,
    pub bytes: Vec<u8>,
}
pub struct Input {
    pub file: String,
    pub bytes: Vec<u8>,
    pub lines: Option<BTreeSet<usize>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Mutant {
    pub id: String,
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub rule: String,
    /// SHA-256 of the mutant's line without its line ending, so a later run can match a moved line.
    #[serde(
        default,
        rename = "lineSha256",
        skip_serializing_if = "String::is_empty"
    )]
    pub line_sha256: String,
    pub original: String,
    pub replacement: String,
    pub outcome: String,
    pub ms: u128,
    /// The part of `ms` before the test runner started its tests, such as a rebuild, when
    /// the runner printed such a line. `testMs` is the rest of `ms`.
    #[serde(default, rename = "buildMs", skip_serializing_if = "Option::is_none")]
    pub build_ms: Option<u128>,
    #[serde(default, rename = "testMs", skip_serializing_if = "Option::is_none")]
    pub test_ms: Option<u128>,
    #[serde(default, rename = "timeoutMs")]
    pub timeout_ms: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<TestSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub carried: bool,
    /// The one test file whose reported assertion failure killed this mutant.
    #[serde(
        default,
        rename = "killingFile",
        skip_serializing_if = "Option::is_none"
    )]
    pub killing_file: Option<TestFile>,
    /// What `killingFile` reached when the call that made the kill finished its mutant runs.
    /// A later call carries the kill over only when the file still reaches the same content.
    #[serde(
        default,
        rename = "killingFileIdentity",
        skip_serializing_if = "Option::is_none"
    )]
    pub killing_file_identity: Option<FileIdentity>,
    /// The earlier killing file that a recheck runs alone first. Set only from a unique match with an
    /// earlier kill, so a resumed call keeps the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recheck: Option<TestFile>,
    /// The test whose failed-test line the runner printed for this mutant, and the command
    /// that ran it: for a `killed` mutant the test that killed it, for a `timeout` a test that
    /// failed before the limit.
    #[serde(
        default,
        rename = "killingTest",
        skip_serializing_if = "Option::is_none"
    )]
    pub killing_test: Option<KillingTest>,
    /// The earlier killing test that a recheck runs alone first. Set only from a unique match
    /// with an earlier kill or timeout, so a resumed call keeps the plan.
    #[serde(
        default,
        rename = "recheckTest",
        skip_serializing_if = "Option::is_none"
    )]
    pub recheck_test: Option<KillingTest>,
    /// True when the mutant matched exactly one mutant of the earlier result.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub matched: bool,
    /// What the pack's `syntaxCheck` did for this mutant. Absent until the mutant finishes.
    #[serde(
        default,
        rename = "syntaxCheck",
        skip_serializing_if = "Option::is_none"
    )]
    pub syntax_check: Option<SyntaxCheck>,
    /// The runner's line that reported the first failed test, when the run stopped there.
    #[serde(default, rename = "stoppedAt", skip_serializing_if = "Option::is_none")]
    pub stopped_at: Option<String>,
    /// What the covering tests did for this mutant before any full run. Absent when the
    /// mutant had no coverage record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subset: Option<Subset>,
    /// The path that decided the outcome, for a mutant whose command has a switched build:
    /// `switch`, `switch-whole` or `classic`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<DecidedBy>,
    /// Why a mutant that finished on the classic path had no switch.
    #[serde(
        default,
        rename = "classicReason",
        skip_serializing_if = "Option::is_none"
    )]
    pub classic_reason: Option<String>,
    /// Why the mutant has no switch site, when its rule or file could have one.
    #[serde(skip)]
    pub switch_absence: Option<SwitchAbsence>,
    /// What the reach map of the switched build holds for this mutant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<Reach>,
    /// True when the pack's selection runs in shadow mode and would keep this mutant.
    #[serde(
        default,
        rename = "shadowKept",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub shadow_kept: bool,
    #[serde(skip)]
    pub start: usize,
    #[serde(skip)]
    pub end: usize,
    /// The byte range of the node that a switch replaces. `None` when the rule has no switch
    /// template, or when the node is outside executable code.
    #[serde(skip)]
    pub wrap: Option<(usize, usize)>,
}
impl Mutant {
    pub fn apply(&self, source: &[u8]) -> Vec<u8> {
        [
            &source[..self.start],
            self.replacement.as_bytes(),
            &source[self.end..],
        ]
        .concat()
    }
}
#[derive(Debug, Default)]
pub struct Generated {
    pub mutants: Vec<Mutant>,
    pub skipped: Vec<serde_json::Value>,
    pub unmatched: Vec<String>,
    /// For each parsed file, the selected lines that hold executable code. With a `code` query in the
    /// rules, these are the tokens inside its `@code` captures. Without one, they
    /// are all tokens. Tokens inside a grammar extra, such as a comment, never count. A caller compares
    /// these with the mutants to find changed code that no rule mutates.
    pub code_lines: std::collections::BTreeMap<String, BTreeSet<usize>>,
}
pub struct Mutator {
    grammars: Vec<grammar::Loaded>,
    rules: Vec<rules::LoadedRule>,
    code: Vec<Option<std::sync::Arc<tree_sitter::Query>>>,
    select: Option<rules::Selection>,
}
impl Mutator {
    pub fn load(grammars: Vec<Grammar>, text: &str) -> Result<Self, MutatorError> {
        let grammars = grammars
            .into_iter()
            .map(grammar::Loaded::load)
            .collect::<Result<Vec<_>, _>>()?;
        let loaded = rules::load(text, &grammars)?;
        Ok(Self {
            grammars,
            rules: loaded.rules,
            code: loaded.code,
            select: loaded.select,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunResult {
    Passed,
    Failed,
    TimedOut,
    Unviable,
    /// The call's deadline stopped the command before its full limit. The mutant stays pending.
    Cut,
}
/// A test file as the test runner reports it, with the runner's project when it names one.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct TestFile {
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}
/// The file that a path reaches after every symbolic link, and its content.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileIdentity {
    /// The resolved path, relative to the repository top when it is inside it.
    pub target: String,
    /// SHA-256 of the bytes of the resolved file.
    pub sha256: String,
    /// The device of the resolved file. Present only on Unix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<u64>,
    /// The inode of the resolved file. Present only on Unix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inode: Option<u64>,
}
/// One test by the name that the runner prints, and the selected command that runs it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct KillingTest {
    pub name: String,
    pub command: String,
}
/// The outcome of the pack's `syntaxCheck` for one mutant.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyntaxCheck {
    pub status: SyntaxStatus,
    /// A short reason. Present only when `status` is `fail`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SyntaxStatus {
    NotRun,
    Pass,
    Fail,
}
impl SyntaxCheck {
    pub fn not_run() -> Self {
        Self {
            status: SyntaxStatus::NotRun,
            reason: None,
        }
    }
    pub fn pass() -> Self {
        Self {
            status: SyntaxStatus::Pass,
            reason: None,
        }
    }
    pub fn fail(reason: impl Into<String>) -> Self {
        Self {
            status: SyntaxStatus::Fail,
            reason: Some(reason.into()),
        }
    }
}
/// The run of the test units whose measured coverage touches a mutant's line.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Subset {
    /// How many measured units cover the mutant's line.
    pub units: usize,
    /// The command that ran only those units. Absent when no unit covers the line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The time of that command, with its confirming run.
    pub ms: u128,
    /// True when that command proved the kill. Otherwise the full command decided the outcome.
    pub killed: bool,
}
/// Why a mutant has no switch site though its file has a switch form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchAbsence {
    /// The rule has no switch template.
    NoTemplate,
    /// The wrap node is not in executable code.
    OutsideCode,
    /// The wrap node is inside a `@noswitch` capture.
    NoSwitch,
    /// The switch would not parse, or its node cannot nest with another switch.
    DoesNotParse,
}
impl SwitchAbsence {
    /// The short code that telemetry and the result use.
    pub fn code(self) -> &'static str {
        match self {
            Self::NoTemplate => "no-template",
            Self::OutsideCode => "outside-code",
            Self::NoSwitch => "noswitch",
            Self::DoesNotParse => "does-not-parse",
        }
    }
}
/// The path that decided a mutant's outcome.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DecidedBy {
    /// The tests that reach the mutant, in the switched build.
    Switch,
    /// The whole test command, in the switched build.
    SwitchWhole,
    /// The mutant written into the source, and the test command after a rebuild.
    Classic,
}
/// The reach record of one mutant in the switched build.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reach {
    /// How many test programs reached the mutant in the baseline.
    pub units: usize,
    /// How many single tests reached the mutant, when the record names each of them. Then
    /// `command` runs only those tests. Absent when a process reached the mutant outside a
    /// test that the record names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<usize>,
    /// False when a process could have reached the mutant without a record of its test program.
    pub complete: bool,
    /// The command that runs only the tests, or else the test programs, that reach the
    /// mutant. Absent when the record is not complete, or when no program reaches the mutant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TestSelection {
    Related,
    Selected,
    /// The earlier killing file alone killed the mutant.
    Recheck,
    /// The units that cover the mutant's line killed the mutant.
    Covering,
    /// A check of the run's own spec, which runs the same test runner, killed the mutant.
    Checks,
}
pub trait Runner {
    fn run(&mut self, timeout: Duration) -> Result<RunResult, MutatorError>;
    fn test_command(&self, _file: &str) -> Option<(&str, TestSelection)> {
        None
    }
    fn run_mutant(
        &mut self,
        _mutant: &Mutant,
        timeout: Duration,
    ) -> Result<RunResult, MutatorError> {
        self.run(timeout)
    }
    /// The test file that the last `run_mutant` call proved killed the mutant, if any.
    /// Each call takes the value, so it never applies to a later mutant.
    fn take_killing_file(&mut self) -> Option<TestFile> {
        None
    }
    /// All the time that the runner waited before its commands could start, such as for a
    /// slot that other runs hold. A mutant's time leaves out what this sum grew by.
    fn waited(&self) -> Duration {
        Duration::ZERO
    }
    /// The test whose failed-test line the last mutant's runs printed, with its command.
    /// Each call takes the value, so it never applies to a later mutant.
    fn take_killing_test(&mut self) -> Option<KillingTest> {
        None
    }
    /// The command and test selection that decided the last `run_mutant` call, when they differ
    /// from `test_command`. Each call takes the value, so it never applies to a later mutant.
    fn take_command(&mut self) -> Option<(String, TestSelection)> {
        None
    }
    /// What the pack's `syntaxCheck` did during the last `run_mutant` call, if the runner knows.
    /// Each call takes the value, so it never applies to a later mutant.
    fn take_syntax_check(&mut self) -> Option<SyntaxCheck> {
        None
    }
    /// The line that stopped the last `run_mutant` call at its first failed test, if any.
    /// Each call takes the value, so it never applies to a later mutant.
    fn take_stopped_at(&mut self) -> Option<String> {
        None
    }
    /// The time that the test runs of the last mutant spent before their runner started
    /// tests, such as a rebuild. `None` when no run printed a line that starts tests. Each
    /// call takes the value, so it never applies to a later mutant.
    fn take_build_time(&mut self) -> Option<Duration> {
        None
    }
    /// What the covering tests did during the last `run_mutant` call, if they had a record.
    /// Each call takes the value, so it never applies to a later mutant.
    fn take_subset(&mut self) -> Option<Subset> {
        None
    }
    /// True when the runner expects to decide this mutant without a rebuild. Such mutants
    /// run before the others.
    fn first(&self, _mutant: &Mutant) -> bool {
        false
    }
    /// True when `run_switched` can try this mutant.
    fn switches(&self, _mutant: &Mutant) -> bool {
        false
    }
    /// Decides the mutant without a change to the source, when the runner can. `None` means
    /// that the mutant runs the classic way: the core writes it into the source and calls
    /// `run_mutant`. A cut run is `Some(RunResult::Cut)`.
    fn run_switched(
        &mut self,
        _mutant: &Mutant,
        _timeout: Duration,
    ) -> Result<Option<RunResult>, MutatorError> {
        Ok(None)
    }
    /// The path that decided the last mutant, and its reach record, when the runner records
    /// them. Each call takes the value, so it never applies to a later mutant.
    fn take_path(&mut self) -> Option<(DecidedBy, Option<Reach>)> {
        None
    }
    /// Called after each mutant, when the source holds its original bytes again.
    fn after_restore(&mut self, _deadline: Instant) -> Result<(), MutatorError> {
        Ok(())
    }
    /// The full per-mutant limit for the mutant that starts next. `default` is the limit that
    /// the caller gave the loop. The loop reads it before each mutant, and again after
    /// `before_classic`, so a limit that the runner learns there applies to that mutant.
    fn limit(&self, default: Duration) -> Duration {
        default
    }
    /// Called before the core writes a mutant into the source, while every source file holds
    /// its original bytes. `Ok(false)` leaves the mutant `pending` and ends the loop, as a cut
    /// does. The time of this call is not a part of the mutant's time.
    fn before_classic(&mut self, _deadline: Instant) -> Result<bool, MutatorError> {
        Ok(true)
    }
    /// Time left before `deadline` for the mutant whose command starts next.
    fn time_left(&mut self, deadline: Instant) -> Duration {
        deadline.saturating_duration_since(adlc_base::clock::now())
    }
}
