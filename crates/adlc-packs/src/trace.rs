//! Request-local command metadata. Command text is never recorded.
use crate::command::{Exit, Limits};
use serde_json::{Value, json};
use std::{cell::RefCell, time::Duration};

pub const COMMAND_LIMIT: usize = 1000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    Test,
    Check,
    Static,
    Format,
    Baseline,
    Mutant,
    Syntax,
    #[default]
    Other,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Check => "check",
            Self::Static => "static",
            Self::Format => "format",
            Self::Baseline => "baseline",
            Self::Mutant => "mutant",
            Self::Syntax => "syntax",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Default)]
pub struct Trace {
    pub commands: Vec<Value>,
    pub commands_dropped: u64,
    pub causes: Vec<&'static str>,
    /// Why a related selection ran every tested package, for the run log.
    pub every_package: Vec<&'static str>,
    /// Why a selected test command was not narrowed to its changed test files.
    pub narrow_fallbacks: Vec<&'static str>,
    /// The test commands of this request that did not pass. Only the owner's handover text
    /// reads them; the run log never records command text.
    pub failed: Vec<FailedRun>,
}

/// A test command of this request that did not pass: its text, its log and how long it ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedRun {
    pub command: String,
    pub log: Option<std::path::PathBuf>,
    pub took: Duration,
    pub timed_out: bool,
}

/// The most failed runs that one request keeps.
const FAILED_LIMIT: usize = 16;

thread_local! {
    static ACTIVE: RefCell<Option<Trace>> = const { RefCell::new(None) };
}

pub fn recording<T>(f: impl FnOnce() -> T) -> (T, Trace) {
    struct Restore(Option<Trace>);
    impl Drop for Restore {
        fn drop(&mut self) {
            ACTIVE.with(|active| *active.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(ACTIVE.with(|active| active.replace(Some(Trace::default()))));
    let result = f();
    (result, take())
}

pub fn take() -> Trace {
    ACTIVE.with(|active| {
        active
            .borrow_mut()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    })
}

/// Run `f` and drop any cause it notes; the caller notes the cause it keeps.
pub fn without_causes<T>(f: impl FnOnce() -> T) -> T {
    let kept = ACTIVE.with(|active| active.borrow().as_ref().map(|trace| trace.causes.len()));
    let result = f();
    if let Some(kept) = kept {
        ACTIVE.with(|active| {
            if let Some(trace) = active.borrow_mut().as_mut() {
                trace.causes.truncate(kept);
            }
        });
    }
    result
}

/// Add the commands of `other`, which another thread recorded, to this request.
/// Its causes stay out: they belong to work whose result this request does not use.
pub(crate) fn absorb_commands(other: Trace) {
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let Some(trace) = active.as_mut() else { return };
        for command in other.commands {
            if trace.commands.len() == COMMAND_LIMIT {
                trace.commands_dropped += 1;
            } else {
                trace.commands.push(command);
            }
        }
        trace.commands_dropped += other.commands_dropped;
    });
}

pub fn cause(cause: &'static str) {
    ACTIVE.with(|active| {
        if let Some(trace) = active.borrow_mut().as_mut()
            && !trace.causes.contains(&cause)
        {
            trace.causes.push(cause);
        }
    });
}

/// Notes why a related selection ran every tested package, for the run log.
pub fn every_package(id: &'static str) {
    ACTIVE.with(|active| {
        if let Some(trace) = active.borrow_mut().as_mut()
            && !trace.every_package.contains(&id)
        {
            trace.every_package.push(id);
        }
    });
}

/// Notes why a selected test command was not narrowed to its changed test files, and
/// records the cause `test-narrow-fallback`.
pub fn narrow_fallback(reason: &'static str) {
    cause("test-narrow-fallback");
    ACTIVE.with(|active| {
        if let Some(trace) = active.borrow_mut().as_mut()
            && !trace.narrow_fallbacks.contains(&reason)
        {
            trace.narrow_fallbacks.push(reason);
        }
    });
}

/// True when the current request has noted `cause`.
pub fn noted(cause: &str) -> bool {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .is_some_and(|trace| trace.causes.contains(&cause))
    })
}

/// The test commands of this request that did not pass, in run order.
pub fn failed_runs() -> Vec<FailedRun> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map(|trace| trace.failed.clone())
            .unwrap_or_default()
    })
}

/// Notes a test or baseline command of this request that did not pass.
pub(crate) fn failed_run(command: &str, limits: &Limits, took: Duration, exit: Exit) {
    if exit == Exit::Code(0) || !matches!(limits.kind, Kind::Test | Kind::Baseline) {
        return;
    }
    ACTIVE.with(|active| {
        if let Some(trace) = active.borrow_mut().as_mut()
            && trace.failed.len() < FAILED_LIMIT
        {
            trace.failed.push(FailedRun {
                command: command.to_owned(),
                log: limits.log.clone(),
                took,
                timed_out: exit == Exit::TimedOut,
            });
        }
    });
}

pub(crate) fn command(limits: &Limits, took: Duration, exit: Option<Exit>) {
    record_command(limits, None, took, exit);
}

/// Records a command that ran, with the key of its text (see
/// [`crate::command::running::key`]). The trace never holds the text itself.
pub(crate) fn command_ran(limits: &Limits, text: &str, took: Duration, exit: Exit) {
    record_command(
        limits,
        Some(crate::command::running::key(text)),
        took,
        Some(exit),
    );
}

/// The keys of the commands that this request has run so far, oldest first.
pub fn command_keys() -> Vec<String> {
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .map(|trace| {
                trace
                    .commands
                    .iter()
                    .filter_map(|command| command["key"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn record_command(limits: &Limits, key: Option<String>, took: Duration, exit: Option<Exit>) {
    ACTIVE.with(|active| {
        let mut active = active.borrow_mut();
        let Some(trace) = active.as_mut() else { return };
        if trace.commands.len() == COMMAND_LIMIT {
            trace.commands_dropped += 1;
            return;
        }
        let exit = match exit {
            Some(Exit::Code(code)) => json!(code),
            Some(Exit::Signal) => json!("signal"),
            Some(Exit::TimedOut) => json!("timeout"),
            None => json!("not-run"),
        };
        let mut command = json!({
            "id": limits.id, "kind": limits.kind.as_str(),
            "ms": took.as_millis().min(u64::MAX as u128) as u64, "exit": exit
        });
        if let Some(key) = key {
            command["key"] = json!(key);
        }
        trace.commands.push(command);
    });
}
