//! Decides whether a slow Appendix check runs at `build` or is put off to the final tree
//! before `pull-request` (contract §6, "`build`: slow checks at the end"). A check is put
//! off only when it is slow, is not the only proof of new work, and a later review may
//! change the code.
use crate::command::running;
use adlc_ticket::spec;
use std::path::Path;

/// The recorded time above which a check counts as slow.
pub(crate) const SLOW_MS: u64 = 20_000;

pub(crate) struct Inputs<'a> {
    /// A review step with a fixer comes after this build.
    pub(crate) later_review: bool,
    /// The test files frozen by `test-first` or `base-proof`.
    pub(crate) frozen: &'a [String],
    /// The files that this build changed.
    pub(crate) build_changed: &'a [String],
    /// The run folder with `check-command-times.json`.
    pub(crate) run_dir: &'a Path,
    /// Commands of flaky checks.
    pub(crate) flaky: &'a [String],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Defer(&'static str),
    Now(&'static str),
}

fn command_words(command: &str) -> Vec<String> {
    crate::command::words(command)
}

fn is_browser(command: &str) -> bool {
    command_words(command).iter().any(|word| {
        word.starts_with("--browser") || word.contains("storybook") || word.contains("playwright")
    })
}

fn word_names(word: &str, path: &str) -> bool {
    let word = word.strip_prefix("./").unwrap_or(word);
    word == path
        || word
            .rsplit_once('=')
            .is_some_and(|(_, value)| value.strip_prefix("./").unwrap_or(value) == path)
}

fn names_any(command: &str, files: &[String]) -> bool {
    let words = command_words(command);
    files.iter().any(|file| {
        let folder = file.rsplit_once('/').map(|(folder, _)| folder);
        words.iter().any(|word| {
            word_names(word, file)
                || folder.is_some_and(|folder| {
                    word_names(word, folder)
                        || word
                            .strip_prefix("./")
                            .unwrap_or(word)
                            .strip_prefix(folder)
                            .is_some_and(|rest| rest.starts_with('/'))
                })
        })
    })
}

/// The decision for one Appendix check. `done` is the Done-when line that the check proves.
pub(crate) fn decide(inputs: &Inputs<'_>, check: &spec::Check, done: &str) -> Decision {
    let recorded = running::earlier(inputs.run_dir, &check.command);
    let slow = recorded.as_ref().is_some_and(|(ms, _)| *ms > SLOW_MS) || is_browser(&check.command);
    if !slow {
        return Decision::Now("fast");
    }
    if done.contains("Not built yet:") || names_any(&check.command, inputs.frozen) {
        return Decision::Now("proof");
    }
    if !inputs.later_review {
        return Decision::Now("no-later-review");
    }
    if recorded
        .as_ref()
        .is_some_and(|(_, exit)| exit != &serde_json::json!(0))
    {
        return Decision::Now("failed-recently");
    }
    if inputs.flaky.iter().any(|command| command == &check.command) {
        return Decision::Now("flaky");
    }
    if names_any(&check.command, inputs.build_changed) {
        return Decision::Now("changed-file");
    }
    if check.command.contains("visual") {
        return Decision::Now("reviewer-evidence");
    }
    Decision::Defer(if is_browser(&check.command) {
        "slow-browser"
    } else {
        "slow"
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::running::TIMES_FILE;

    fn check(command: &str) -> spec::Check {
        spec::Check {
            number: 1,
            line: 1,
            command: command.into(),
        }
    }

    #[test]
    fn batch_and_defer_conditions_match_the_contract() {
        let dir = adlc_conformance::fixture::Scratch::temp("check-defer");
        let top = dir.path.clone();
        let set_time = |command: &str, ms: u64, exit: i64| {
            let mut values: serde_json::Map<String, serde_json::Value> =
                std::fs::read(top.join(TIMES_FILE))
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .unwrap_or_default();
            values.insert(
                command.into(),
                serde_json::json!({"ms": ms, "exit": exit, "at": 1}),
            );
            std::fs::write(
                top.join(TIMES_FILE),
                serde_json::Value::Object(values).to_string(),
            )
            .unwrap();
        };
        let frozen = vec!["src/cart.test.ts".to_string()];
        let changed_file = vec!["src/cart.ts".to_string()];
        fn input<'a>(
            top: &'a Path,
            later_review: bool,
            frozen: &'a [String],
            changed: &'a [String],
        ) -> Inputs<'a> {
            Inputs {
                later_review,
                frozen,
                build_changed: changed,
                run_dir: top,
                flaky: &[],
            }
        }
        let slow = "vitest run --browser -t Card";
        set_time(slow, 60_000, 0);
        let rows: Vec<(&str, Inputs<'_>, &str, bool)> = vec![
            (
                "slow browser check with later review",
                input(&top, true, &frozen, &[]),
                "Done.",
                true,
            ),
            (
                "fast check",
                input(&top, true, &frozen, &[]),
                "Done.",
                false,
            ),
            (
                "proof of new work",
                input(&top, true, &frozen, &[]),
                "Not built yet: card",
                false,
            ),
            (
                "names a frozen test",
                input(&top, true, &frozen, &[]),
                "Card renders",
                false,
            ),
            (
                "no later review",
                input(&top, false, &frozen, &[]),
                "Done.",
                false,
            ),
            (
                "changed file it names",
                input(&top, true, &frozen, &changed_file),
                "Card renders",
                false,
            ),
        ];
        for (name, inputs, done, defer) in rows {
            let command = match name {
                "fast check" => "true",
                "names a frozen test" => "vitest run --browser src/cart.test.ts",
                "proof of new work" => "vitest run --browser -t Card",
                "changed file it names" => "vitest run --browser src/cart.ts",
                _ => slow,
            };
            let decision = decide(&inputs, &check(command), done);
            assert_eq!(
                matches!(decision, Decision::Defer(_)),
                defer,
                "{name}: {decision:?}"
            );
        }
        // A fast command never defers.
        assert_eq!(
            decide(&input(&top, true, &[], &[]), &check("true"), "Done"),
            Decision::Now("fast")
        );
        // A failed recent run runs now.
        set_time(slow, 60_000, 1);
        assert_eq!(
            decide(&input(&top, true, &[], &[]), &check(slow), "Done"),
            Decision::Now("failed-recently")
        );
        set_time(slow, 60_000, 0);
        assert!(matches!(
            decide(
                &Inputs {
                    flaky: &[slow.to_string()],
                    ..input(&top, true, &[], &[])
                },
                &check(slow),
                "Done"
            ),
            Decision::Now("flaky")
        ));
    }
}
