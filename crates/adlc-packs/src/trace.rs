//! Request-local command metadata. Command text is never recorded.
use crate::command::{Exit, Limits};
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    time::Duration,
};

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
    /// Why a selected test command was not narrowed to its changed test files. A changed test
    /// data file adds its path after the reason, such as `data-file:path/to/cases.jsonl`.
    pub narrow_fallbacks: Vec<String>,
    /// The mode and timing of a check that resolved `test.selection: "auto"`.
    pub test_selection: Option<TestSelectionTrace>,
    /// The test commands of this request that did not pass. Only the owner's handover text
    /// reads them; the run log never records command text.
    pub failed: Vec<FailedRun>,
    /// The tree label of this request's commands, when the run inputs can be read.
    pub tree: Option<String>,
    /// For each recorded command: true when it ran off the builder tree ([`without_tree`])
    /// and so carries no tree label.
    pub untreed: Vec<bool>,
}

/// The mode, reason and duration of a check that resolved `test.selection: "auto"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TestSelectionTrace {
    pub mode: &'static str,
    pub reason: Option<&'static str>,
    pub ms: u64,
}

/// A test command of this request that did not pass: its text, its log and how long it ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedRun {
    pub command: String,
    pub log: Option<std::path::PathBuf>,
    pub took: Duration,
    pub timed_out: bool,
    pub exit: Exit,
}

/// The most failed runs that one request keeps.
const FAILED_LIMIT: usize = 16;

thread_local! {
    static ACTIVE: RefCell<Option<Trace>> = const { RefCell::new(None) };
    static RERUN: Cell<u32> = const { Cell::new(0) };
    static WITHOUT_TREE: Cell<u32> = const { Cell::new(0) };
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
        let tree = trace.tree.clone();
        let mut untreed = other.untreed.into_iter();
        for mut command in other.commands {
            let untreed = untreed.next().unwrap_or(false);
            if !untreed
                && let Some(tree) = &tree
                && command.get("tree").is_none()
            {
                command["tree"] = json!(tree);
            }
            if trace.commands.len() == COMMAND_LIMIT {
                trace.commands_dropped += 1;
            } else {
                trace.commands.push(command);
                trace.untreed.push(untreed);
            }
        }
        trace.commands_dropped += other.commands_dropped;
    });
}

/// Sets the tree label that this request's command entries carry.
pub fn tree(label: impl Into<String>) {
    ACTIVE.with(|active| {
        if let Some(trace) = active.borrow_mut().as_mut() {
            trace.tree = Some(label.into());
        }
    });
}

/// The tree label of this request, when one is set and `without_tree` is not active.
pub(crate) fn current_tree() -> Option<String> {
    if WITHOUT_TREE.with(Cell::get) > 0 {
        return None;
    }
    ACTIVE.with(|active| {
        active
            .borrow()
            .as_ref()
            .and_then(|trace| trace.tree.clone())
    })
}

/// Runs `f` with the commands it runs marked as running off the builder's tree: their
/// command entries carry no `tree` field, also when another thread absorbs them.
pub(crate) fn without_tree<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            WITHOUT_TREE.with(|count| count.set(self.0));
        }
    }
    let _restore = Restore(WITHOUT_TREE.with(|count| {
        let old = count.get();
        count.set(old.saturating_add(1));
        old
    }));
    f()
}

/// Runs `f` with the commands it runs marked as contract-required reruns.
pub fn command_rerun<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(u32);
    impl Drop for Restore {
        fn drop(&mut self) {
            RERUN.with(|count| count.set(self.0));
        }
    }
    let _restore = Restore(RERUN.with(|count| {
        let old = count.get();
        count.set(old.saturating_add(1));
        old
    }));
    f()
}

/// True while the current thread runs a contract-required rerun command.
pub(crate) fn is_rerun() -> bool {
    RERUN.with(|count| count.get() > 0)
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
pub fn narrow_fallback(reason: impl Into<String>) {
    cause("test-narrow-fallback");
    let reason = reason.into();
    ACTIVE.with(|active| {
        if let Some(trace) = active.borrow_mut().as_mut()
            && !trace.narrow_fallbacks.contains(&reason)
        {
            trace.narrow_fallbacks.push(reason);
        }
    });
}

/// Notes the mode, reason and duration of a check that resolved `test.selection: "auto"`.
/// The last check that resolved it wins.
pub fn test_selection(mode: &'static str, reason: Option<&'static str>, ms: u64) {
    ACTIVE.with(|active| {
        if let Some(trace) = active.borrow_mut().as_mut() {
            trace.test_selection = Some(TestSelectionTrace { mode, reason, ms });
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
                exit,
            });
        }
    });
}

pub(crate) fn command(limits: &Limits, took: Duration, exit: Option<Exit>) {
    record_command(limits, None, took, exit, None);
}

/// Records a command that ran, with the key of its text (see
/// [`crate::command::running::key`]). The trace never holds the text itself.
pub(crate) fn command_ran(
    limits: &Limits,
    text: &str,
    took: Duration,
    exit: Exit,
    build: Option<Duration>,
) {
    record_command(
        limits,
        Some(crate::command::running::key(text)),
        took,
        Some(exit),
        build,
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

fn record_command(
    limits: &Limits,
    key: Option<String>,
    took: Duration,
    exit: Option<Exit>,
    build: Option<Duration>,
) {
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
        let ms = took.as_millis().min(u64::MAX as u128) as u64;
        let mut command = json!({
            "id": limits.id, "kind": limits.kind.as_str(),
            "ms": ms, "exit": exit
        });
        if let Some(key) = key {
            command["key"] = json!(key);
        }
        if matches!(limits.kind, Kind::Test | Kind::Baseline)
            && let Some(build) = build
        {
            let build_ms = build.as_millis().min(u64::MAX as u128) as u64;
            command["buildMs"] = json!(build_ms);
            command["testMs"] = json!(ms.saturating_sub(build_ms));
        }
        if is_rerun() {
            command["rerun"] = json!(true);
        }
        let untreed = WITHOUT_TREE.with(Cell::get) > 0;
        if !untreed && let Some(tree) = &trace.tree {
            command["tree"] = json!(tree);
        }
        trace.commands.push(command);
        trace.untreed.push(untreed);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_tree_drops_the_tree_label_also_when_absorbed() {
        let (_, trace) = recording(|| {
            tree("tree-a");
            without_tree(|| {
                record_command(
                    &Limits::default(),
                    Some("k".into()),
                    Duration::ZERO,
                    Some(Exit::Code(0)),
                    None,
                );
            });
            record_command(
                &Limits::default(),
                Some("k".into()),
                Duration::ZERO,
                Some(Exit::Code(0)),
                None,
            );
        });
        assert!(trace.commands[0].get("tree").is_none(), "{trace:?}");
        assert_eq!(trace.commands[1]["tree"], "tree-a", "{trace:?}");
        let ((), other) = recording(|| {
            without_tree(|| {
                record_command(
                    &Limits::default(),
                    Some("k".into()),
                    Duration::ZERO,
                    Some(Exit::Code(0)),
                    None,
                );
            });
            record_command(
                &Limits::default(),
                Some("k".into()),
                Duration::ZERO,
                Some(Exit::Code(0)),
                None,
            );
        });
        let ((), parent) = recording(|| {
            tree("tree-a");
            absorb_commands(other);
        });
        assert!(parent.commands[0].get("tree").is_none(), "{parent:?}");
        assert_eq!(parent.commands[1]["tree"], "tree-a", "{parent:?}");
    }
}
