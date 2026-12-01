//! `lint-ignore`: an added line that turns off adlc-lint or another tool's check.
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
