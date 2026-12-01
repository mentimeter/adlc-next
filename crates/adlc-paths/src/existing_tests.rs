//! The guard's early form of the `existing-test-change` refusal (contract section 8).
//!
//! `done` refuses a commit that changes an existing test file without an approved reason
//! under `## Changed tests`. The core lists those files here, with the words of that
//! refusal. The guard then denies a tool call that would make the same change, so the
//! agent does not spend a try on it.

use crate::decide::Decision;
use crate::resolve::resolve;
use crate::tools::Target;
use serde_json::Value;

/// The text that `done` adds to its refusal when an appended line holds a focus or
/// skip marker.
pub const MARKER_NEXT: &str = " If a match is not a focus or skip marker, reword the line. Otherwise, list the file with a reason under ## Changed tests.";

/// Existing test files that `done` would refuse to see changed, and that refusal's words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExistingTests {
    /// Test files of the run's base that the approved `## Changed tests` does not list.
    pub files: Vec<ExistingTest>,
    /// The refusal's message. `{paths}` stands for the file the call changes.
    pub reason: String,
    /// The refusal's next action. `{paths}` stands for the file the call changes.
    pub next: String,
}

/// One existing test file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExistingTest {
    /// The path from the repository root.
    pub path: String,
    /// The focus and skip markers of the packs whose test globs match the path.
    pub markers: Vec<String>,
    /// The file's text. Without it, the guard reads the file in the worktree.
    pub text: Option<String>,
}

/// The denial for a call that changes an existing test the way `done` refuses.
/// Only pure appends without a focus or skip marker pass, through the file tools.
pub fn check(root: &str, tests: &ExistingTests, tool: &str, args: &Value) -> Option<Decision> {
    if tests.files.is_empty() {
        return None;
    }
    let name = tool.to_ascii_lowercase();
    if matches!(name.as_str(), "bash" | "shell") {
        let command = args["command"].as_str()?;
        let line = crate::shell::known_writes(command, args["workdir"].as_str(), root)?;
        for cmd in &line.commands {
            // A hard link leaves its source writable under the new name.
            let exact = cmd
                .targets
                .iter()
                .chain(&cmd.redirects)
                .chain(cmd.links.iter().flat_map(|link| {
                    link.places.iter().flat_map(move |place| {
                        std::iter::once(&place.path)
                            .chain((!link.symbolic).then_some(&place.target))
                    })
                }));
            for target in exact {
                if let Some(test) = named(root, tests, target, false) {
                    return Some(denial(tests, test, None));
                }
            }
            let below = cmd
                .subtrees
                .iter()
                .chain(&cmd.bsd_subtrees)
                .chain(&cmd.removed)
                .chain(&cmd.hard_link_sources);
            for target in below {
                if let Some(test) = named(root, tests, target, true) {
                    return Some(denial(tests, test, None));
                }
            }
        }
        return None;
    }
    let access = crate::tools::classify("opencode", tool, args);
    let crate::tools::Access::Write(targets) = access else {
        return None;
    };
    for target in &targets {
        let Some(test) = named(root, tests, target, false) else {
            continue;
        };
        let old = test
            .text
            .clone()
            .or_else(|| std::fs::read_to_string(std::path::Path::new(root).join(&test.path)).ok());
        let new = old
            .as_deref()
            .and_then(|old| written_text(&name, args, old));
        let verdict = match (old.as_deref(), new.as_deref()) {
            (Some(old), Some(new)) => appended(old, new, &test.markers),
            // Without the old or new text, the guard cannot prove an append.
            _ => Err(None),
        };
        if let Err(marker) = verdict {
            return Some(denial(tests, test, marker));
        }
    }
    None
}

/// The listed test that `target` names, or holds when `below` is set.
fn named<'a>(
    root: &str,
    tests: &'a ExistingTests,
    target: &Target,
    below: bool,
) -> Option<&'a ExistingTest> {
    let paths = resolve(root, target.cwd.as_deref(), &target.raw).ok()?;
    let written: Vec<&String> = paths.text.iter().chain(&paths.written).collect();
    tests.files.iter().find(|test| {
        written.iter().any(|path| {
            path.eq_ignore_ascii_case(&test.path)
                || (below
                    && (path.is_empty()
                        || test.path.len() > path.len()
                            && test.path[..path.len()].eq_ignore_ascii_case(path)
                            && test.path.as_bytes()[path.len()] == b'/'))
        })
    })
}

fn text<'a>(args: &'a Value, keys: [&str; 2]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| args.get(*key).and_then(Value::as_str))
}

/// The file's text after a `write`, `edit` or `multiedit` call, when the guard can read it.
fn written_text(tool: &str, args: &Value, old: &str) -> Option<String> {
    let replace = |current: &str, edit: &Value| -> Option<String> {
        let from = text(edit, ["oldString", "old_string"])?;
        let to = text(edit, ["newString", "new_string"])?;
        let all = edit
            .get("replaceAll")
            .or_else(|| edit.get("replace_all"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if from.is_empty() {
            return None;
        }
        if !current.contains(from) {
            // The tool refuses the edit and writes nothing.
            return Some(current.to_string());
        }
        Some(if all {
            current.replace(from, to)
        } else {
            current.replacen(from, to, 1)
        })
    };
    match tool {
        "write" => args["content"].as_str().map(str::to_string),
        "edit" => replace(old, args),
        "multiedit" => args["edits"]
            .as_array()?
            .iter()
            .try_fold(old.to_string(), |current, edit| replace(&current, edit)),
        _ => None,
    }
}

/// `Ok` when `new` keeps the lines of `old` and appends no marker. This is the rule
/// of `done`: trailing blank lines of `old` do not count.
fn appended(old: &str, new: &str, markers: &[String]) -> Result<(), Option<String>> {
    let mut lines: Vec<&str> = old.split('\n').collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    let mut rest = new;
    for line in lines {
        let (next, after) = rest.split_once('\n').unwrap_or((rest, ""));
        if next != line {
            return Err(None);
        }
        rest = after;
    }
    match find_marker(rest, markers) {
        Some(marker) => Err(Some(marker.to_string())),
        None => Ok(()),
    }
}

fn identifier(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

/// The first marker in `text`, at identifier boundaries, as the packs match it.
fn find_marker<'a>(text: &str, markers: &'a [String]) -> Option<&'a str> {
    markers.iter().map(String::as_str).find(|marker| {
        let Some(first) = marker.chars().next() else {
            return false;
        };
        let starts = identifier(first);
        let ends = marker.chars().next_back().is_some_and(identifier);
        text.match_indices(marker).any(|(start, _)| {
            (!starts || !text[..start].chars().next_back().is_some_and(identifier))
                && (!ends
                    || !text[start + marker.len()..]
                        .chars()
                        .next()
                        .is_some_and(identifier))
        })
    })
}

fn denial(tests: &ExistingTests, test: &ExistingTest, marker: Option<String>) -> Decision {
    let paths = format!("`{}`", test.path);
    let mut reason = tests.reason.replace("{paths}", &paths);
    let mut next = tests.next.replace("{paths}", &paths);
    if let Some(marker) = marker {
        reason.push_str(&format!(" {paths} adds `{marker}`."));
        next.push_str(MARKER_NEXT);
    }
    Decision::Deny { reason, next }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listed() -> ExistingTests {
        ExistingTests {
            files: vec![ExistingTest {
                path: "tests/fee.test.ts".into(),
                markers: vec![".only(".into(), "it.skip".into()],
                text: Some("it('a', () => {});\n\n".into()),
            }],
            reason: "Changes {paths} without a reason.".into(),
            next: "Restore {paths}.".into(),
        }
    }

    fn decide(tool: &str, args: Value) -> Option<Decision> {
        check("/synthetic/repo", &listed(), tool, &args)
    }

    #[test]
    fn appends_through_file_tools_pass() {
        assert_eq!(
            decide(
                "write",
                json!({"filePath":"tests/fee.test.ts","content":"it('a', () => {});\nit('b', () => {});\n"})
            ),
            None
        );
        assert_eq!(
            decide(
                "edit",
                json!({"filePath":"tests/fee.test.ts","oldString":"it('a', () => {});\n","newString":"it('a', () => {});\nit('b', () => {});\n"})
            ),
            None
        );
    }

    #[test]
    fn rewrites_markers_and_shell_writes_deny_with_the_refusal_words() {
        let Some(Decision::Deny { reason, next }) = decide(
            "edit",
            json!({"filePath":"tests/fee.test.ts","oldString":"'a'","newString":"'c'"}),
        ) else {
            panic!("a rewrite must deny");
        };
        assert_eq!(reason, "Changes `tests/fee.test.ts` without a reason.");
        assert_eq!(next, "Restore `tests/fee.test.ts`.");
        let Some(Decision::Deny { reason, next }) = decide(
            "edit",
            json!({"filePath":"tests/fee.test.ts","oldString":"});\n","newString":"});\nit.skip('b', () => {});\n"}),
        ) else {
            panic!("an appended marker must deny");
        };
        assert!(reason.ends_with("adds `it.skip`."), "{reason}");
        assert!(next.ends_with(MARKER_NEXT), "{next}");
        for command in [
            "rm tests/fee.test.ts",
            "echo x > tests/fee.test.ts",
            "rm -r tests",
        ] {
            assert!(
                decide("bash", json!({ "command": command })).is_some(),
                "{command}"
            );
        }
        assert!(decide("apply_patch", json!({"patchText":"*** Begin Patch\n*** Update File: tests/fee.test.ts\n@@\n-x\n+y\n*** End Patch"})).is_some());
    }

    #[test]
    fn other_files_pass() {
        assert_eq!(
            decide(
                "write",
                json!({"filePath":"tests/new.test.ts","content":"x"})
            ),
            None
        );
        assert_eq!(
            decide("bash", json!({"command":"rm tests/new.test.ts"})),
            None
        );
        assert_eq!(
            decide("read", json!({"filePath":"tests/fee.test.ts"})),
            None
        );
    }
}
