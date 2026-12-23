//! `lint-ignore`: an added line that turns off adlc-lint or another tool's check, or an added
//! `lint.ignore` entry in `.adlc/config.json`.
use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    markers: Vec<String>,
}

/// Remove whitespace and fold ASCII case, so `# type:ignore` matches `type: ignore`.
fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

pub(super) fn parse(text: &str) -> Result<Vec<String>, String> {
    let invalid =
        || "Invalid lint-ignore data. Use one list of unique, nonblank markers.".to_string();
    let data: Data = serde_json::from_str(text).map_err(|_| invalid())?;
    let mut markers: Vec<String> = data.markers.iter().map(|m| fold(m)).collect();
    let count = markers.len();
    markers.sort();
    markers.dedup();
    if count == 0 || markers.len() != count || markers.iter().any(String::is_empty) {
        return Err(invalid());
    }
    Ok(markers)
}

fn markers() -> &'static [String] {
    static MARKERS: OnceLock<Vec<String>> = OnceLock::new();
    MARKERS.get_or_init(|| {
        parse(include_str!("../../lint-ignore.json")).expect("validated embedded lint-ignore data")
    })
}

fn has_marker(line: &str) -> bool {
    let line = fold(line);
    markers()
        .iter()
        .any(|marker| line.contains(marker.as_str()))
}

pub(super) fn added_marker(old: &str, new: &str) -> bool {
    super::adds_line(old, new, has_marker)
}

/// The `lint.ignore` entries of config text. `None` when the text is not JSON or the
/// setting has the wrong shape.
fn config_entries(text: &str) -> Option<Vec<serde_json::Value>> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let Some(lint) = value.as_object()?.get("lint") else {
        return Some(Vec::new());
    };
    let Some(list) = lint.as_object()?.get("ignore") else {
        return Some(Vec::new());
    };
    list.as_array().cloned()
}

/// True when the new config has a `lint.ignore` entry that the old config does not have.
/// A changed entry counts as added. New text that cannot be read counts as added.
pub(super) fn added_config_entry(old: &str, new: &str) -> bool {
    let Some(added) = config_entries(new) else {
        return old != new;
    };
    let mut known = config_entries(old).unwrap_or_default();
    added
        .iter()
        .any(|entry| match known.iter().position(|k| k == entry) {
            Some(at) => {
                known.swap_remove(at);
                false
            }
            None => true,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_data_parses() {
        assert!(markers().iter().any(|m| m == "adlc-lint-ignore"));
    }

    #[test]
    fn refuses_empty_blank_and_repeated_markers() {
        for text in [
            r#"{"markers":[]}"#,
            r#"{"markers":[" "]}"#,
            r#"{"markers":["noqa","NO QA"]}"#,
            r#"{"markers":["noqa"],"extra":1}"#,
        ] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn counts_new_and_changed_config_entries() {
        let entry = r#"{"rules":["r"],"paths":["fixtures/a.json"],"reason":"This fixture holds synthetic keys"}"#;
        let with = |entries: &[&str]| format!(r#"{{"lint":{{"ignore":[{}]}}}}"#, entries.join(","));
        assert!(added_config_entry("{}", &with(&[entry])));
        assert!(added_config_entry("", &with(&[entry])));
        assert!(!added_config_entry(&with(&[entry]), &with(&[entry])));
        assert!(!added_config_entry(&with(&[entry]), "{}"));
        assert!(added_config_entry(&with(&[entry]), &with(&[entry, entry])));
        let wider = entry.replace("fixtures/a.json", "fixtures/**");
        assert!(added_config_entry(&with(&[entry]), &with(&[&wider])));
        assert!(!added_config_entry("{}", r#"{"test":{"command":"x"}}"#));
        assert!(added_config_entry("{}", "{"));
        assert!(added_config_entry("{}", r#"{"lint":{"ignore":{}}}"#));
        assert!(!added_config_entry("{", "{"));
    }

    #[test]
    fn counts_only_new_marker_lines() {
        let line = "// eslint-disable-next-line no-console\n";
        assert!(added_marker("", line));
        assert!(!added_marker(line, line));
        assert!(added_marker(line, &format!("{line}{line}")));
        assert!(!added_marker(&format!("x\n{line}"), "x\n"));
        assert!(added_marker("", "x = 1  # NOQA: E501\n"));
        assert!(added_marker("", "x = f()  # type:ignore[call]\n"));

        use crate::{Diff, FileChange, RepoRules, SignalId, SignalSet, Source, Status};
        let file = |path: &str, status, old: Option<&str>, new: Option<&str>| FileChange {
            path: path.into(),
            status,
            old: old.map(str::to_owned),
            new: new.map(str::to_owned),
            binary: false,
            mode_changed: false,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated: false,
            same_bytes: false,
        };
        let test = || file("src/fee.test.ts", Status::Added, None, Some(line));
        let production = || file("src/fee.ts", Status::Modified, Some("run();\n"), Some(line));
        let config = || {
            file(
                ".adlc/config.json",
                Status::Modified,
                Some("{}"),
                Some(r#"{"lint":{"ignore":[{"rules":["r"]}]}}"#),
            )
        };
        for (files, want_test, want_production) in [
            (vec![test()], true, false),
            (
                vec![file(
                    "tests/fee.rs",
                    Status::Modified,
                    Some("run();\n"),
                    Some(line),
                )],
                true,
                false,
            ),
            (vec![production()], false, true),
            (
                vec![file(
                    "src/__mocks__/fee.ts",
                    Status::Added,
                    None,
                    Some(line),
                )],
                false,
                true,
            ),
            (vec![config()], false, true),
            (vec![test(), production()], true, true),
            (vec![production(), test()], true, true),
            (vec![test(), config()], true, true),
            (
                vec![{
                    let mut binary = test();
                    binary.binary = true;
                    binary
                }],
                true,
                false,
            ),
            (
                vec![{
                    let mut link = test();
                    link.symlink_changed = true;
                    link
                }],
                false,
                false,
            ),
            (
                vec![
                    {
                        let mut generated = test();
                        generated.generated = true;
                        generated
                    },
                    file("README.md", Status::Modified, Some("before"), Some("after")),
                ],
                false,
                false,
            ),
            (
                vec![file(
                    "src/fee.test.ts",
                    Status::Modified,
                    Some(line),
                    Some(line),
                )],
                false,
                false,
            ),
            (
                vec![file(
                    "src/fee.test.ts",
                    Status::Renamed {
                        from: "src/fee.ts".into(),
                    },
                    Some("run();\n"),
                    Some(line),
                )],
                false,
                true,
            ),
            (
                vec![file(
                    "src/fee.ts",
                    Status::Renamed {
                        from: "src/fee.test.ts".into(),
                    },
                    Some("run();\n"),
                    Some(line),
                )],
                false,
                true,
            ),
        ] {
            let outcome = crate::diff_rules(
                &Diff {
                    files,
                    ..Diff::default()
                },
                &RepoRules::default(),
            );
            let mut signals = SignalSet::default();
            signals.merge(outcome.raised);
            assert_eq!(
                signals.contains(SignalId::TestLintIgnore),
                want_test,
                "{:?}",
                signals.ids()
            );
            assert_eq!(
                signals.contains(SignalId::LintIgnore),
                want_production,
                "{:?}",
                signals.ids()
            );
            if want_test {
                let recorded: SignalSet =
                    serde_json::from_str(&serde_json::to_string(&signals).unwrap()).unwrap();
                assert!(
                    recorded
                        .iter()
                        .any(|s| s.id == SignalId::TestLintIgnore && s.from == Source::Diff)
                );
                let steps = crate::steps::derive(&recorded, crate::steps::ORDER);
                assert!(steps.reviewers.iter().any(|reviewer| reviewer == "tests"));
                if !want_production && recorded.ids() == ["test-lint-ignore"] {
                    assert!(steps.steps.iter().any(|step| step == "minimal"));
                    assert_eq!(steps.reviewers, ["tests"]);
                }
                if want_production {
                    for reviewer in ["correctness", "security"] {
                        assert!(steps.reviewers.iter().any(|found| found == reviewer));
                    }
                }
            }
        }
        let test_ignore = crate::Signal {
            id: SignalId::TestLintIgnore,
            from: Source::Diff,
            reason: "A test adds an ignore.".into(),
        };
        for other in SignalId::ALL {
            let mut signals = SignalSet::default();
            signals.merge([crate::Signal {
                id: other,
                from: Source::Diff,
                reason: "Synthetic signal.".into(),
            }]);
            let before = crate::steps::derive(&signals, crate::steps::ORDER);
            signals.merge([test_ignore.clone()]);
            let after = crate::steps::derive(&signals, crate::steps::ORDER);
            for step in &before.steps {
                assert!(
                    step == "minimal" || after.steps.contains(step),
                    "{other:?}: {step}"
                );
            }
            for reviewer in &before.reviewers {
                assert!(after.reviewers.contains(reviewer), "{other:?}: {reviewer}");
            }
        }
    }
}
