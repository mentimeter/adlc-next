//! What the result of a Done-when command check proves about its test.
//!
//! A command that exits 0 proves nothing when its runner reports that no test ran. ADLC reads
//! test counts only from runner summaries that it can match to the command, as for related
//! test selection. Anything it cannot read is `no-verdict`, never a refusal.
use crate::command::Exit;
use crate::related_results::{self, Count};

/// The trace cause of a build refusal for a Done-when check that ran no test (contract §6,
/// "`build`: a Done-when check that runs no test").
pub const CHECK_RAN_NO_TEST_CAUSE: &str = "check-ran-no-test";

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
    if !complete {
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
