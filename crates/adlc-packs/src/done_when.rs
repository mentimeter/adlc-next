//! What the result of a Done-when command check proves about its test.
//!
//! A command that exits 0 proves nothing when its runner reports that no test ran. ADLC reads
//! test counts only from runner summaries that it can match to the command, as for related
//! test selection. Anything it cannot read is `no-verdict`, never a refusal.
use crate::command::Exit;
use crate::related_results::{self, Count};
use crate::steps::Ctx;

/// The trace cause of a build refusal for a Done-when check that ran no test (contract §6,
/// "`build`: a Done-when check that runs no test").
pub const CHECK_RAN_NO_TEST_CAUSE: &str = "check-ran-no-test";
/// The run-folder file that records the kind of each Done-when check on the run base
/// (contract §6, "`build`: the kind of a Done-when check on the run base").
pub const BASE_FILE: &str = "done-when-base.json";
/// The schema of [`BASE_FILE`].
pub const BASE_SCHEMA: &str = "adlc.done-when-base/1";

/// What one Done-when command check showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    /// The command exited 0 and its output shows a test that ran and passed.
    PassesRan,
    /// The command exited 0 and its runner reported zero executed tests.
    PassesVacuous,
    /// The command failed with a nonzero exit and was not a setup failure.
    Fails,
    /// The result is unreadable, timed out, a signal or a setup failure.
    NoVerdict,
}

impl CheckKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PassesRan => "passes-ran",
            Self::PassesVacuous => "passes-vacuous",
            Self::Fails => "fails",
            Self::NoVerdict => "no-verdict",
        }
    }
}

/// Classifies the result of the Done-when check `command`. `output` is the whole output when
/// `complete` is true; a cut or late output gives `no-verdict`.
pub fn classify(command: &str, exit: Exit, output: &str, complete: bool) -> CheckKind {
    if crate::steps::selected_runner(command) == crate::related_results::Runner::Other || !complete
    {
        return CheckKind::NoVerdict;
    }
    match exit {
        Exit::TimedOut | Exit::Signal => CheckKind::NoVerdict,
        Exit::Code(0) => classify_pass(command, output, true),
        Exit::Code(_) => {
            if is_setup_failure(output) {
                CheckKind::NoVerdict
            } else {
                CheckKind::Fails
            }
        }
    }
}

/// Classifies a command that exited 0. A known runner that reports zero executed tests is
/// `PassesVacuous`; a known runner that reports executed tests is `PassesRan`; any other
/// output, an unknown runner included, is `NoVerdict`.
pub fn classify_pass(command: &str, output: &str, complete: bool) -> CheckKind {
    match related_results::classify(crate::steps::selected_runner(command), output, complete) {
        Count::KnownPositive(_) => CheckKind::PassesRan,
        Count::KnownZero => CheckKind::PassesVacuous,
        Count::Unknown => CheckKind::NoVerdict,
    }
}

fn is_setup_failure(output: &str) -> bool {
    crate::check_tool::missing_tool(output).is_some()
}

/// Records the kind of each Done-when command check `checks` on the run base, in
/// [`BASE_FILE`]. A passing base run on the same run, tree and command comes from the
/// existing cache and does not run again. Any failure, timeout or unreadable output is
/// `no-verdict`. This never refuses and never changes the build result.
pub fn record_base(ctx: &Ctx, step: &str, checks: &[(usize, String)]) {
    let raw_base = crate::changes::base(ctx.run_dir).ok();
    if checks.iter().all(|(_, command)| {
        crate::steps::selected_runner(command) == crate::related_results::Runner::Other
    }) {
        let entries: Vec<_> = checks
            .iter()
            .map(|(number, command)| {
                serde_json::json!({
                    "check": number,
                    "command": command,
                    "kind": CheckKind::NoVerdict.as_str(),
                })
            })
            .collect();
        let record = serde_json::json!({
            "schema": BASE_SCHEMA,
            "base": raw_base.unwrap_or_default(),
            "checks": entries,
        });
        let _ = adlc_evidence::write_atomic(
            &ctx.run_dir.join(BASE_FILE),
            format!("{record}\n").as_bytes(),
        );
        return;
    }
    let base = raw_base
        .as_deref()
        .and_then(|commit| crate::base_proof::resolve_commit(ctx.top, commit).ok());
    let mut export: Option<Option<(crate::base_proof::BaseExport, String, String)>> = None;
    let mut entries = Vec::with_capacity(checks.len());
    for (number, command) in checks {
        if crate::steps::selected_runner(command) == crate::related_results::Runner::Other {
            entries.push(serde_json::json!({
                "check": number,
                "command": command,
                "kind": CheckKind::NoVerdict.as_str(),
            }));
            continue;
        }
        let cache = base.as_deref().and_then(|base| {
            crate::base_proof::RunCache::new(
                ctx,
                "done-when",
                base,
                &[command.as_str()],
                "done-when",
            )
            .ok()
        });
        let kind =
            if let Some(ran_tests) = cache.as_ref().and_then(crate::base_proof::RunCache::passed) {
                if ran_tests {
                    CheckKind::PassesRan
                } else {
                    CheckKind::PassesVacuous
                }
            } else if base.is_some() {
                let tree = export
                    .get_or_insert_with(|| crate::base_failures::base_export(ctx))
                    .as_ref()
                    .map(|(tree, _, _)| tree);
                let Some(tree) = tree else {
                    entries.push(serde_json::json!({
                        "check": number,
                        "command": command,
                        "kind": CheckKind::NoVerdict.as_str(),
                    }));
                    continue;
                };
                let kind = run_base_check(ctx, step, *number, command, tree);
                if matches!(kind, CheckKind::PassesRan | CheckKind::PassesVacuous)
                    && let Some(cache) = &cache
                {
                    cache.record(kind == CheckKind::PassesRan);
                }
                kind
            } else {
                CheckKind::NoVerdict
            };
        entries.push(serde_json::json!({
            "check": number,
            "command": command,
            "kind": kind.as_str(),
        }));
    }
    let record = serde_json::json!({
        "schema": BASE_SCHEMA,
        "base": base.or(raw_base).unwrap_or_default(),
        "checks": entries,
    });
    let _ = adlc_evidence::write_atomic(
        &ctx.run_dir.join(BASE_FILE),
        format!("{record}\n").as_bytes(),
    );
}

fn run_base_check(
    ctx: &Ctx,
    step: &str,
    number: usize,
    command: &str,
    tree: &crate::base_proof::BaseExport,
) -> CheckKind {
    let id = format!("check-{number}-base");
    crate::trace::recording(|| {
        let Ok(limits) = crate::steps::limits(ctx, step, &id) else {
            return CheckKind::NoVerdict;
        };
        let Ok((ran, _)) = crate::base_proof::run_in_export(tree, command, &limits, &[]) else {
            return CheckKind::NoVerdict;
        };
        let log = std::fs::read(crate::steps::log_path(ctx, step, &id))
            .ok()
            .filter(|bytes| bytes.len() < crate::command::LOG_BYTES);
        let complete = matches!(ran.exit, Exit::Code(_))
            && !ran.late_output
            && ran.stderr.is_some()
            && log.is_some();
        let output = log.map_or_else(String::new, |bytes| {
            String::from_utf8_lossy(&bytes).into_owned()
        });
        classify(command, ran.exit, &output, complete)
    })
    .0
}

/// The refusal text for a Done-when check that ran no test.
pub fn vacuous_message(number: usize, command: &str) -> String {
    format!(
        "Check {number} (`{command}`) exited 0, but its output shows that no test ran. A check that runs no test proves nothing about Done-when line {number}."
    )
}

/// The next action for a Done-when check that ran no test.
pub fn vacuous_next(number: usize, command: &str) -> String {
    format!(
        "Fix the filter of Check {number} (`{command}`) so that it runs the test that proves Done-when line {number}, then call done."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `conformance/vectors/packs/done-when.jsonl`. Each line is one command result and
    /// the kind it gives; a vacuous result also pins the refusal text and next action.
    #[test]
    fn done_when_vectors_pass() {
        let cases = adlc_conformance::vectors::load("packs/done-when.jsonl")
            .unwrap_or_else(|error| panic!("{error}"));
        let mut failures = Vec::new();
        for case in &cases {
            let exit = match case.value.get("stop").and_then(|value| value.as_str()) {
                Some("timeout") => Exit::TimedOut,
                Some("signal") => Exit::Signal,
                _ => Exit::Code(
                    i32::try_from(
                        case.value
                            .get("exit")
                            .and_then(|value| value.as_i64())
                            .unwrap_or(0),
                    )
                    .expect("exit code"),
                ),
            };
            let output = format!("{}\n", case.str("output"));
            let complete = case
                .value
                .get("complete")
                .and_then(|value| value.as_bool())
                .unwrap_or(true);
            let kind = classify(case.str("command"), exit, &output, complete);
            if kind.as_str() != case.str("expect") {
                failures.push(format!(
                    "{}: kind should be {}, not {}",
                    case.at(),
                    case.str("expect"),
                    kind.as_str()
                ));
            }
            if kind == CheckKind::PassesVacuous {
                let number = 7usize;
                let message = vacuous_message(number, case.str("command"));
                let next = vacuous_next(number, case.str("command"));
                for text in case
                    .value
                    .get("messageIncludes")
                    .and_then(|value| value.as_array())
                    .into_iter()
                    .flatten()
                {
                    let text = text.as_str().unwrap_or_default();
                    if !message.contains(text) {
                        failures.push(format!("{}: message lacks {text:?}: {message}", case.at()));
                    }
                }
                for text in case
                    .value
                    .get("nextIncludes")
                    .and_then(|value| value.as_array())
                    .into_iter()
                    .flatten()
                {
                    let text = text.as_str().unwrap_or_default();
                    if !next.contains(text) {
                        failures.push(format!("{}: next lacks {text:?}: {next}", case.at()));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }
}
