//! Validation of an agent's proposed related-test plan. A plan is not execution evidence.
//! Parsing does not authorize execution. For example, a command may invoke `sh -c` or
//! another interpreter directly. The caller must enforce its trust root and runner policy
//! before execution.
use std::collections::BTreeSet;

use serde_json::{Map, Value};

pub const SCHEMA: &str = "adlc.related-tests/1";
pub const MAX_PLAN_BYTES: usize = 256 * 1024;
pub const MAX_COMMANDS: usize = 128;
pub const MAX_TESTS_PER_COMMAND: usize = 512;
pub const MAX_TOTAL_TESTS: usize = 4096;
pub const MAX_COMMAND_BYTES: usize = 4096;
pub const MAX_REASON_BYTES: usize = 2048;
pub const MAX_PATH_BYTES: usize = 4096;
pub const MAX_NAME_BYTES: usize = 1024;
pub const MAX_UNCERTAINTY_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub tree: String,
    pub commands: Vec<PlannedCommand>,
    pub uncertainty: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedCommand {
    pub command: String,
    pub reason: String,
    pub tests: Vec<PlannedTest>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlannedTest {
    pub path: String,
    pub name: Option<String>,
}

/// The words of `command`, to compare two spellings of one command. A command that does not
/// parse compares as its text.
fn command_words(command: &str) -> Vec<String> {
    crate::command::parse(command).map_or_else(
        |_| vec![command.to_owned()],
        |words| words.into_iter().map(|word| word.text).collect(),
    )
}

/// Whether two commands have the same words, as [`keeps_failed`] compares them.
pub(crate) fn same_words(left: &str, right: &str) -> bool {
    command_words(left) == command_words(right)
}

/// Checks that `plan` keeps each command of `failed`: the test commands that failed in the last
/// check on the plan's tree (contract §11.1, "Related test selection"). The tree did not change,
/// so a plan that drops one would let the check pass without the failed tests.
pub fn keeps_failed(plan: &Plan, failed: &[String]) -> Result<(), String> {
    let planned: BTreeSet<Vec<String>> = plan
        .commands
        .iter()
        .map(|command| command_words(&command.command))
        .collect();
    let dropped: Vec<&String> = failed
        .iter()
        .filter(|command| !planned.contains(&command_words(command)))
        .collect();
    if dropped.is_empty() {
        return Ok(());
    }
    Err(format!(
        "The plan leaves out {}, which failed in the last check on this tree. The tree did not change, so the plan must run each failed command again. Keep each command of this JSON list unchanged: {}.",
        dropped
            .iter()
            .map(|command| format!("`{}`", command.replace('`', "'")))
            .collect::<Vec<_>>()
            .join(", "),
        serde_json::to_string(failed).unwrap_or_default()
    ))
}

/// Parse a plan for a full Git tree object ID. If supplied, every required path must be
/// listed by at least one command. This checks the proposal, not whether a test ran.
/// It does not resolve paths, check Git objects or authorize execution. The parser accepts
/// direct interpreter invocations such as `sh -c`; the caller must enforce a trust root and
/// runner policy before running any command.
pub fn parse(
    json: &str,
    expected_tree: &str,
    required_paths: Option<&[String]>,
) -> Result<Plan, String> {
    if json.len() > MAX_PLAN_BYTES {
        return Err(format!(
            "Plan exceeds {MAX_PLAN_BYTES} bytes. Shorten the plan."
        ));
    }
    if !object_id(expected_tree) {
        return Err("Expected tree must be a full 40- or 64-digit Git object ID. Supply the implementation tree ID.".into());
    }
    let value: Value = serde_json::from_str(json)
        .map_err(|e| format!("Plan is not valid JSON: {e}. Supply a JSON object."))?;
    reject_duplicate_keys(json)?;
    let object = read_object(
        &value,
        "Plan",
        &["schema", "tree", "commands", "uncertainty"],
    )?;
    if text(object, "schema", "Plan")? != SCHEMA {
        return Err(format!("Plan schema is not {SCHEMA}. Use that schema."));
    }
    let tree = text(object, "tree", "Plan")?;
    if !object_id(tree) {
        return Err("Plan tree must be a full 40- or 64-digit Git object ID. Supply the implementation tree ID.".into());
    }
    if !tree.eq_ignore_ascii_case(expected_tree) {
        return Err("Plan tree does not match the implementation tree. Select tests again for the current tree.".into());
    }
    // A judge often sends close shapes: a list of strings is joined with spaces, and null or an
    // empty list counts as no uncertainty.
    let uncertainty = match object.get("uncertainty") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.clone()),
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .map(|item| {
                    item.as_str().ok_or_else(|| {
                        "Plan `uncertainty` must be a string or a list of strings. Fix that field."
                            .to_owned()
                    })
                })
                .collect::<Result<Vec<_>, _>>()?
                .join(" "),
        ),
        Some(_) => {
            return Err(
                "Plan `uncertainty` must be a string or a list of strings. Fix that field.".into(),
            );
        }
    };
    // A list with no text, such as `[]`, counts as no uncertainty.
    let uncertainty = uncertainty.filter(|value| {
        !value.trim().is_empty() || object.get("uncertainty").is_some_and(Value::is_string)
    });
    if let Some(value) = &uncertainty
        && (value.len() > MAX_UNCERTAINTY_BYTES || value.chars().any(char::is_control))
    {
        return Err(format!(
            "Plan `uncertainty` must be at most {MAX_UNCERTAINTY_BYTES} bytes and contain no control characters. Fix that field."
        ));
    }
    let commands = array(object, "commands", "Plan")?;
    if commands.len() > MAX_COMMANDS {
        return Err(format!(
            "Plan has more than {MAX_COMMANDS} commands. Shorten the plan."
        ));
    }
    let mut result = Vec::with_capacity(commands.len());
    let mut command_ids = BTreeSet::new();
    let mut test_count = 0;
    let mut paths = BTreeSet::new();
    for (index, value) in commands.iter().enumerate() {
        let at = format!("Command {}", index + 1);
        let object = read_object(value, &at, &["command", "reason", "tests"])?;
        let command = checked_text(object, "command", &at, MAX_COMMAND_BYTES)?;
        let words = crate::command::parse(command)
            .map_err(|e| format!("{at} cannot be parsed: {} {}", e.message, e.next))?;
        let mut before_program = true;
        let identity: Vec<_> = words
            .into_iter()
            .map(|word| {
                let assignment = before_program && word.assignment_ok;
                if !assignment {
                    before_program = false;
                }
                (word.text, assignment)
            })
            .collect();
        if !command_ids.insert(identity) {
            return Err(format!(
                "{at} duplicates another command. List each command once."
            ));
        }
        let reason = checked_text(object, "reason", &at, MAX_REASON_BYTES)?;
        let tests = array(object, "tests", &at)?;
        if tests.len() > MAX_TESTS_PER_COMMAND {
            return Err(format!(
                "{at} has more than {MAX_TESTS_PER_COMMAND} tests. Shorten the list."
            ));
        }
        test_count += tests.len();
        if test_count > MAX_TOTAL_TESTS {
            return Err(format!(
                "Plan has more than {MAX_TOTAL_TESTS} tests. Shorten the list."
            ));
        }
        let mut test_ids = BTreeSet::new();
        let mut selected = Vec::with_capacity(tests.len());
        for (test_index, value) in tests.iter().enumerate() {
            let test_at = format!("{at}, test {}", test_index + 1);
            let object = read_object(value, &test_at, &["path", "name"])?;
            let path = text(object, "path", &test_at)?;
            check_path(path, &test_at)?;
            let name = optional_text(object, "name", &test_at, MAX_NAME_BYTES)?;
            let test = PlannedTest {
                path: path.to_owned(),
                name,
            };
            if !test_ids.insert(test.clone()) {
                return Err(format!(
                    "{test_at} duplicates a test identity in this command. List each path and name once per command."
                ));
            }
            paths.insert(test.path.clone());
            selected.push(test);
        }
        result.push(PlannedCommand {
            command: command.to_owned(),
            reason: reason.to_owned(),
            tests: selected,
        });
    }
    if let Some(required) = required_paths {
        for path in required {
            check_path(path, "Required path")?;
            if !paths.contains(path) {
                return Err(format!(
                    "A required path is missing from the plan: {path:?}. Add it to a command's tests."
                ));
            }
        }
    }
    Ok(Plan {
        tree: tree.to_ascii_lowercase(),
        commands: result,
        uncertainty,
    })
}

fn object_id(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn read_object<'a>(
    value: &'a Value,
    at: &str,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, String> {
    let object = value
        .as_object()
        .ok_or_else(|| format!("{at} must be an object. Fix the plan shape."))?;
    if object.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err(format!(
            "{at} has an unknown field. Use only: {}.",
            allowed.join(", ")
        ));
    }
    Ok(object)
}

fn text<'a>(object: &'a Map<String, Value>, key: &str, at: &str) -> Result<&'a str, String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{at} needs a string `{key}`. Fix the plan shape."))
}

fn checked_text<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    at: &str,
    max: usize,
) -> Result<&'a str, String> {
    let value = text(object, key, at)?;
    if value.trim().is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return Err(format!(
            "{at} `{key}` must be nonempty, at most {max} bytes and contain no control characters. Fix that field."
        ));
    }
    Ok(value)
}

fn optional_text(
    object: &Map<String, Value>,
    key: &str,
    at: &str,
    max: usize,
) -> Result<Option<String>, String> {
    if object.contains_key(key) {
        Ok(Some(checked_text(object, key, at, max)?.to_owned()))
    } else {
        Ok(None)
    }
}

fn array<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    at: &str,
) -> Result<&'a Vec<Value>, String> {
    object
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{at} needs an array `{key}`. Fix the plan shape."))
}

fn check_path(path: &str, at: &str) -> Result<(), String> {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path
            .chars()
            .any(|c| c.is_control() || "\\:\"<>|?*".contains(c))
        || path.split('/').any(|part| {
            let stem = part.split('.').next().unwrap_or("");
            let device = [
                "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
                "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
                "LPT9",
            ]
            .iter()
            .any(|reserved| stem.eq_ignore_ascii_case(reserved));
            part.is_empty()
                || part == "."
                || part == ".."
                || part.eq_ignore_ascii_case(".git")
                || part.ends_with(['.', ' '])
                || device
        })
    {
        return Err(format!(
            "{at} needs a safe relative repository path of at most {MAX_PATH_BYTES} bytes, with `/` separators. Fix the path."
        ));
    }
    Ok(())
}

// Value maps overwrite duplicate keys. Scan valid JSON separately so an ambiguous field
// cannot change meaning between this validator and another reader. JSON parsing above
// already checks syntax and limits nesting; this scan only tracks object keys.
fn reject_duplicate_keys(json: &str) -> Result<(), String> {
    fn whitespace(bytes: &[u8], i: &mut usize) {
        while bytes.get(*i).is_some_and(u8::is_ascii_whitespace) {
            *i += 1;
        }
    }
    fn string(bytes: &[u8], i: &mut usize) -> String {
        let start = *i;
        *i += 1;
        while bytes[*i] != b'"' {
            if bytes[*i] == b'\\' {
                *i += 1;
            }
            *i += 1;
        }
        *i += 1;
        serde_json::from_slice(&bytes[start..*i]).expect("valid JSON string")
    }
    fn value(bytes: &[u8], i: &mut usize) -> Result<(), String> {
        whitespace(bytes, i);
        match bytes[*i] {
            b'{' => {
                *i += 1;
                let mut keys = BTreeSet::new();
                whitespace(bytes, i);
                while bytes[*i] != b'}' {
                    let key = string(bytes, i);
                    if !keys.insert(key) {
                        return Err(
                            "Plan has a duplicate object field. List each field once.".into()
                        );
                    }
                    whitespace(bytes, i);
                    *i += 1; // colon
                    value(bytes, i)?;
                    whitespace(bytes, i);
                    if bytes[*i] == b',' {
                        *i += 1;
                        whitespace(bytes, i);
                    }
                }
                *i += 1;
            }
            b'[' => {
                *i += 1;
                whitespace(bytes, i);
                while bytes[*i] != b']' {
                    value(bytes, i)?;
                    whitespace(bytes, i);
                    if bytes[*i] == b',' {
                        *i += 1;
                    }
                    whitespace(bytes, i);
                }
                *i += 1;
            }
            b'"' => {
                string(bytes, i);
            }
            _ => {
                while bytes
                    .get(*i)
                    .is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b',' | b']' | b'}'))
                {
                    *i += 1;
                }
            }
        }
        Ok(())
    }
    value(json.as_bytes(), &mut 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn related_plan_validation_rows() {
        let tree = "a".repeat(40);
        let base = json!({
            "schema": SCHEMA,
            "tree": tree,
            "commands": [{
                "command": "cargo test example",
                "reason": "Covers the changed behavior",
                "tests": [{"path": "tests/example.rs", "name": "example"}]
            }]
        });
        // Name, plan JSON, expected tree, required paths, expected error text.
        type Row<'a> = (
            &'a str,
            String,
            String,
            Option<Vec<String>>,
            Option<&'a str>,
        );
        let mut rows: Vec<Row> = Vec::new();
        let expected = "a".repeat(40);
        let parsed = parse(&base.to_string(), &expected, None).unwrap();
        assert_eq!(parsed.tree, expected);
        assert_eq!(parsed.commands[0].tests[0].path, "tests/example.rs");
        assert_eq!(parsed.commands[0].tests[0].name.as_deref(), Some("example"));
        assert_eq!(parsed.uncertainty, None);
        // Close shapes of `uncertainty`: a list of strings is joined, and null is absent.
        for (replacement, uncertainty) in [
            (
                json!(["One gap.", "Another gap."]),
                Some("One gap. Another gap."),
            ),
            (json!([]), None),
            (json!([" "]), None),
            (Value::Null, None),
        ] {
            let mut value = base.clone();
            value["uncertainty"] = replacement;
            let parsed = parse(&value.to_string(), &expected, None).unwrap();
            assert_eq!(parsed.uncertainty.as_deref(), uncertainty, "{value}");
        }
        rows.push((
            "valid",
            base.to_string(),
            expected.clone(),
            Some(vec!["tests/example.rs".into()]),
            None,
        ));
        for (label, field, replacement, error) in [
            ("schema", "schema", json!("adlc.related-tests/2"), "schema"),
            ("tree format", "tree", json!("short"), "tree"),
            (
                "stale tree",
                "tree",
                json!("b".repeat(40)),
                "does not match",
            ),
            ("missing commands", "commands", Value::Null, "array"),
            ("unknown field", "verified", json!(true), "unknown field"),
            (
                "uncertainty control",
                "uncertainty",
                json!("one\ntwo"),
                "uncertainty",
            ),
            (
                "uncertainty long",
                "uncertainty",
                json!("x".repeat(MAX_UNCERTAINTY_BYTES + 1)),
                "uncertainty",
            ),
            (
                "uncertainty list long",
                "uncertainty",
                json!(["x".repeat(MAX_UNCERTAINTY_BYTES), "y"]),
                "uncertainty",
            ),
            (
                "uncertainty list control",
                "uncertainty",
                json!(["one\ntwo"]),
                "uncertainty",
            ),
            (
                "uncertainty list of other values",
                "uncertainty",
                json!(["one", 2]),
                "uncertainty",
            ),
            ("uncertainty number", "uncertainty", json!(3), "uncertainty"),
        ] {
            let mut value = base.clone();
            value[field] = replacement;
            rows.push((
                label,
                value.to_string(),
                expected.clone(),
                None,
                Some(error),
            ));
        }
        for (label, field, replacement, error) in [
            ("empty command", "command", json!(" "), "command"),
            ("command control", "command", json!("tool\targ"), "command"),
            (
                "command long",
                "command",
                json!("x".repeat(MAX_COMMAND_BYTES + 1)),
                "command",
            ),
            ("no program", "command", json!("A=value"), "no program"),
            (
                "shell pipe",
                "command",
                json!("tool | other"),
                "shell character",
            ),
            (
                "shell semicolon",
                "command",
                json!("tool; other"),
                "shell character",
            ),
            ("unclosed quote", "command", json!("tool 'x"), "unclosed"),
            ("empty reason", "reason", json!("  "), "reason"),
            ("reason control", "reason", json!("a\u{7f}b"), "reason"),
            (
                "reason long",
                "reason",
                json!("x".repeat(MAX_REASON_BYTES + 1)),
                "reason",
            ),
            ("tests wrong shape", "tests", json!({}), "array"),
            (
                "command status",
                "status",
                json!("verified"),
                "unknown field",
            ),
        ] {
            let mut value = base.clone();
            value["commands"][0][field] = replacement;
            rows.push((
                label,
                value.to_string(),
                expected.clone(),
                None,
                Some(error),
            ));
        }
        for (label, field, replacement, error) in [
            ("absolute", "path", json!("/tests/example.rs"), "path"),
            ("parent", "path", json!("tests/../example.rs"), "path"),
            ("dot", "path", json!("tests/./example.rs"), "path"),
            ("empty part", "path", json!("tests//example.rs"), "path"),
            ("backslash", "path", json!("tests\\example.rs"), "path"),
            ("drive", "path", json!("C:/example.rs"), "path"),
            ("wildcard", "path", json!("tests/*.rs"), "path"),
            ("git dir", "path", json!(".git/config"), "path"),
            ("device", "path", json!("tests/CON.txt"), "path"),
            ("trailing dot", "path", json!("tests/example."), "path"),
            ("path control", "path", json!("tests/a\nb"), "path"),
            (
                "long path",
                "path",
                json!("x".repeat(MAX_PATH_BYTES + 1)),
                "path",
            ),
            ("empty name", "name", json!(""), "name"),
            ("null name", "name", Value::Null, "name"),
            (
                "long name",
                "name",
                json!("x".repeat(MAX_NAME_BYTES + 1)),
                "name",
            ),
            ("test status", "verified", json!(true), "unknown field"),
        ] {
            let mut value = base.clone();
            value["commands"][0]["tests"][0][field] = replacement;
            rows.push((
                label,
                value.to_string(),
                expected.clone(),
                None,
                Some(error),
            ));
        }
        let mut empty = base.clone();
        empty["commands"] = json!([]);
        empty["uncertainty"] = json!("");
        rows.push((
            "empty plan and uncertainty",
            empty.to_string(),
            expected.clone(),
            None,
            None,
        ));
        let mut unnamed = base.clone();
        unnamed["commands"][0]["tests"][0]
            .as_object_mut()
            .unwrap()
            .remove("name");
        rows.push((
            "unnamed test",
            unnamed.to_string(),
            expected.clone(),
            None,
            None,
        ));
        let mut custom = base.clone();
        custom["commands"][0]["command"] = json!("custom-tool 'a | b'");
        custom["commands"][0]["tests"] = json!([]);
        custom["uncertainty"] = json!("Custom output is not recognized");
        rows.push((
            "custom without tests",
            custom.to_string(),
            expected.clone(),
            None,
            None,
        ));
        let mut interpreter = custom.clone();
        interpreter["commands"][0]["command"] = json!("sh -c 'printf hello'");
        rows.push((
            "direct interpreter needs execution authorization",
            interpreter.to_string(),
            expected.clone(),
            None,
            None,
        ));
        rows.push((
            "missing required",
            custom.to_string(),
            expected.clone(),
            Some(vec!["tests/example.rs".into()]),
            Some("missing"),
        ));
        rows.push((
            "invalid required",
            base.to_string(),
            expected.clone(),
            Some(vec!["../x".into()]),
            Some("Required path"),
        ));
        let mut duplicate = base.clone();
        duplicate["commands"]
            .as_array_mut()
            .unwrap()
            .push(json!({"command": "cargo  test 'example'", "reason": "same", "tests": []}));
        rows.push((
            "duplicate command",
            duplicate.to_string(),
            expected.clone(),
            None,
            Some("duplicates another command"),
        ));
        let mut duplicate_args = base.clone();
        duplicate_args["commands"][0]["command"] = json!("tool KEY=value");
        duplicate_args["commands"]
            .as_array_mut()
            .unwrap()
            .push(json!({"command": "tool 'KEY=value'", "reason": "same", "tests": []}));
        rows.push((
            "duplicate argument quoting",
            duplicate_args.to_string(),
            expected.clone(),
            None,
            Some("duplicates another command"),
        ));
        let mut duplicate = base.clone();
        duplicate["commands"][0]["tests"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path": "tests/example.rs", "name": "example"}));
        rows.push((
            "duplicate test in one command",
            duplicate.to_string(),
            expected.clone(),
            None,
            Some("duplicates a test"),
        ));
        let mut configurations = base.clone();
        configurations["commands"].as_array_mut().unwrap().push(json!({"command": "cargo test example --features other", "reason": "Another configuration", "tests": [{"path": "tests/example.rs", "name": "example"}]}));
        rows.push((
            "same test in different commands",
            configurations.to_string(),
            expected.clone(),
            None,
            None,
        ));
        let mut distinct = base.clone();
        distinct["commands"][0]["tests"]
            .as_array_mut()
            .unwrap()
            .push(json!({"path": "tests/example.rs", "name": "other"}));
        rows.push((
            "distinct test names",
            distinct.to_string(),
            expected.clone(),
            None,
            None,
        ));
        let mut too_many = base.clone();
        too_many["commands"] = json!(vec![
            json!({"command": "tool", "reason": "reason", "tests": []});
            MAX_COMMANDS + 1
        ]);
        rows.push((
            "command count",
            too_many.to_string(),
            expected.clone(),
            None,
            Some("commands"),
        ));
        let mut too_many = base.clone();
        too_many["commands"][0]["tests"] =
            json!(vec![json!({"path": "a"}); MAX_TESTS_PER_COMMAND + 1]);
        rows.push((
            "test count",
            too_many.to_string(),
            expected.clone(),
            None,
            Some("tests"),
        ));
        let mut too_many = base.clone();
        too_many["commands"] = json!(
            (0..=MAX_TOTAL_TESTS / MAX_TESTS_PER_COMMAND)
                .map(|batch| {
                    let count = if batch == MAX_TOTAL_TESTS / MAX_TESTS_PER_COMMAND {
                        1
                    } else {
                        MAX_TESTS_PER_COMMAND
                    };
                    let tests: Vec<_> = (0..count)
                        .map(|index| json!({"path": format!("tests/{index}")}))
                        .collect();
                    json!({"command": format!("tool {batch}"), "reason": "reason", "tests": tests})
                })
                .collect::<Vec<_>>()
        );
        rows.push((
            "total test count",
            too_many.to_string(),
            expected.clone(),
            None,
            Some("more than 4096 tests"),
        ));
        let mut sha256 = base.clone();
        sha256["tree"] = json!("A".repeat(64));
        rows.push((
            "sha256 and case",
            sha256.to_string(),
            "a".repeat(64),
            None,
            None,
        ));
        rows.push((
            "bad expected",
            base.to_string(),
            "a".into(),
            None,
            Some("Expected tree"),
        ));
        rows.push((
            "invalid json",
            "{".into(),
            expected.clone(),
            None,
            Some("valid JSON"),
        ));
        rows.push(("duplicate field", format!("{{\"schema\":\"{SCHEMA}\",\"schema\":\"{SCHEMA}\",\"tree\":\"{expected}\",\"commands\":[]}}"), expected.clone(), None, Some("duplicate object field")));
        rows.push(("escaped duplicate field", format!("{{\"schema\":\"{SCHEMA}\",\"sch\\u0065ma\":\"{SCHEMA}\",\"tree\":\"{expected}\",\"commands\":[]}}"), expected.clone(), None, Some("duplicate object field")));
        rows.push((
            "plan too large",
            " ".repeat(MAX_PLAN_BYTES + 1),
            expected,
            None,
            Some("exceeds"),
        ));
        for (label, json, tree, required, error) in rows {
            let result = parse(&json, &tree, required.as_deref());
            match error {
                None => assert!(result.is_ok(), "{label}: {result:?}"),
                Some(needle) => assert!(
                    result.as_ref().is_err_and(|e| e.contains(needle)),
                    "{label}: {result:?}"
                ),
            }
        }
        // A plan for an unchanged tree keeps each command that failed in the last check there.
        // Each row: the failed commands, and the text of the refusal.
        let plan = parse(&base.to_string(), &"a".repeat(40), None).unwrap();
        for (label, failed, error) in [
            ("no failed command", vec![], None),
            ("keeps the failed command", vec!["cargo test example"], None),
            ("another spelling", vec!["cargo  test 'example'"], None),
            (
                "drops a failed command",
                vec!["cargo test example", "./check --focused"],
                Some("leaves out `./check --focused`, which failed in the last check"),
            ),
        ] {
            let failed: Vec<String> = failed.into_iter().map(str::to_owned).collect();
            let result = keeps_failed(&plan, &failed);
            match error {
                None => assert!(result.is_ok(), "{label}: {result:?}"),
                Some(needle) => assert!(
                    result.as_ref().is_err_and(|e| e.contains(needle)),
                    "{label}: {result:?}"
                ),
            }
        }
    }
}
