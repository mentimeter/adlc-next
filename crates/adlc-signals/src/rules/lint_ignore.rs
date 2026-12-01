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
    }
}
