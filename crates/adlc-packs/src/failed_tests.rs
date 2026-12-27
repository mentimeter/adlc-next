//! The failed tests of the last test command that failed in any step (contract §6, "The
//! failed tests of a step").
//!
//! ADLC saves the names of the failed tests and the end of the output in the run folder,
//! and the refusal names them. So nobody has to run a broad suite again to find them. When a
//! failed test also failed before the change, or the base test run failed, the refusal says
//! so. The record only names failures: it makes no check pass, and the gate does not read it.
use serde_json::{Value, json};
use std::path::Path;

/// The run-folder file of the record.
pub const FILE: &str = "failed-tests.json";
const SCHEMA: &str = "adlc.failed-tests/1";
/// The most names that one command keeps.
pub(crate) const NAMES_LIMIT: usize = 200;
/// The most lines and bytes of the end of the output that one command keeps.
const TAIL_LINES: usize = 40;
const TAIL_BYTES: usize = 4096;

/// One test command that did not pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub command: String,
    /// How it ended: `exit code 1`, `a signal` or `a timeout`.
    pub exit: String,
    /// The failed tests that the output names, in output order, each once.
    pub tests: Vec<String>,
    /// The failed tests by target, when the pack names each one by target and name.
    pub targets: Vec<crate::test_targets::FailedTest>,
    /// The end of the output.
    pub tail: String,
}

impl Failed {
    /// The record of `command`, which ended with `exit` and wrote `output`.
    pub fn of(command: &str, exit: &str, output: &str) -> Self {
        let targets = if crate::nextest::is_nextest_run(command) {
            crate::test_targets::cargo_failed_tests(command, output)
                .map(|found| found.tests)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let tests = if targets.is_empty() {
            names_of(command, output)
        } else {
            let mut tests = Vec::new();
            for test in &targets {
                if !tests.contains(&test.name) {
                    tests.push(test.name.clone());
                }
            }
            tests
        };
        Self {
            command: command.to_owned(),
            exit: exit.to_owned(),
            tests,
            targets,
            tail: tail(output),
        }
    }
}

/// Whether the recorded failure of a test command is a complete report: the command ran every
/// test (`--no-fail-fast`, which ADLC adds to a whole-suite command) and the record names
/// every failed test, so a rerun of the named tests by name covers the whole failure.
pub fn complete_report(failed: &Failed) -> bool {
    failed
        .command
        .split_whitespace()
        .any(|word| word == "--no-fail-fast")
        && !failed.tests.is_empty()
        && failed.tests.len() < NAMES_LIMIT
}

/// The exit code of a recorded failure (`exit code 101`). A failure that ended another way
/// gives 1, so a flaky record always names a nonzero code.
pub fn exit_code(exit: &str) -> i32 {
    exit.strip_prefix("exit code ")
        .and_then(|code| code.trim().parse::<i32>().ok())
        .filter(|code| *code != 0)
        .unwrap_or(1)
}

/// A test name that the record keeps: no control character and no backtick.
fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 512 && !name.chars().any(|c| c.is_control() || c == '`')
}

/// The failed tests that `output` names on the failed-test lines of a built-in pack
/// (`mutation.stopAt`), such as libtest's `test <name> ... FAILED`. Without the command, only
/// a line with a prefix counts: a line such as `<name> FAILED` is too plain to read in the
/// output of any runner.
pub fn names(output: &str) -> Vec<String> {
    if let Some(report) = crate::nextest::parse_output(output)
        && !report.failed.is_empty()
    {
        let mut names: Vec<String> = Vec::new();
        for failure in report.failed {
            if plain_name(&failure.test.name)
                && !names.contains(&failure.test.name)
                && names.len() < NAMES_LIMIT
            {
                names.push(failure.test.name);
            }
        }
        return names;
    }
    let Ok(packs) = crate::manifest::builtin() else {
        return Vec::new();
    };
    let stops: Vec<_> = packs
        .iter()
        .filter_map(|pack| pack.mutation.stop_at.as_ref())
        .filter(|stop| !stop.prefix.is_empty())
        .collect();
    read(&stops, output)
}

/// The failed tests that the output of `command` names on its failed-test line: the line of
/// the pack whose runner the command runs, or else a line with a prefix.
pub fn names_of(command: &str, output: &str) -> Vec<String> {
    if crate::nextest::is_nextest_run(command) {
        let Some(report) = crate::nextest::parse_output(output) else {
            return Vec::new();
        };
        let mut names: Vec<String> = Vec::new();
        for failure in report.failed {
            if plain_name(&failure.test.name)
                && !names.contains(&failure.test.name)
                && names.len() < NAMES_LIMIT
            {
                names.push(failure.test.name);
            }
        }
        return names;
    }
    let Ok(packs) = crate::manifest::builtin() else {
        return Vec::new();
    };
    let stops: Vec<_> = crate::mutation::stop_for(packs, command)
        .into_iter()
        .collect();
    read(&stops, output)
}

/// A turbo task prefix such as `web:test: ` or `@acme/web:test: `, left out of `line`.
fn without_task_prefix(line: &str) -> &str {
    match line.split_once(": ") {
        Some((head, rest))
            if !head.is_empty()
                && !head.contains(char::is_whitespace)
                && head.matches(':').count() == 1
                && !head.starts_with(':')
                && !head.ends_with(':') =>
        {
            rest
        }
        _ => line,
    }
}

/// The failed test that a Vitest failure header names: `FAIL  [project]  <file> > <suite> >
/// <test>`, with an optional project as `[name]` or `|name|`. The name is `<file> > <suite> >
/// <test>`. The file must be a test file of the pack of Vitest, so a line of another runner
/// names none (contract §6, "The failed tests of a step").
pub(crate) fn vitest_name(line: &str) -> Option<&str> {
    let rest = without_task_prefix(line.trim_start())
        .trim_start()
        .strip_prefix("FAIL ")?
        .trim_start();
    let rest = match rest.chars().next()? {
        open @ ('[' | '|') => {
            let close = if open == '[' { ']' } else { '|' };
            let (_, after) = rest[1..].split_once(close)?;
            after.trim_start()
        }
        _ => rest,
    };
    let name = rest.trim_end();
    let (file, _) = name.split_once(" > ")?;
    let pack = crate::test_targets::file_test_pack()?;
    pack.is_test(file.trim()).then_some(name)
}

/// The failed tests that the Vitest summaries of `output` count: the sum of each
/// `Tests  <n> failed` line, also after a turbo task prefix. `None` when no summary counts a
/// failed test, so ADLC cannot tell that the failure headers name every failed test.
pub(crate) fn vitest_failed_count(output: &str) -> Option<usize> {
    let mut total = 0usize;
    for line in crate::steps::strip_colors(output).lines() {
        let line = without_task_prefix(line.trim_start()).trim_start();
        let Some(rest) = line.strip_prefix("Tests ") else {
            continue;
        };
        let rest = rest.trim_start();
        let Some((count, after)) = rest.split_once(' ') else {
            continue;
        };
        if after.starts_with("failed")
            && let Ok(count) = count.parse::<usize>()
        {
            total = total.checked_add(count)?;
        }
    }
    (total > 0).then_some(total)
}

fn read(stops: &[&crate::manifest::StopAt], output: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in crate::steps::strip_colors(output).lines() {
        let line = line.trim_end_matches('\r');
        if let Some(name) = vitest_name(line)
            && plain_name(name)
            && !names.iter().any(|known| known == name)
            && names.len() < NAMES_LIMIT
        {
            names.push(name.to_owned());
        }
        for stop in stops {
            if let Some(name) = line
                .strip_prefix(stop.prefix.as_str())
                .and_then(|rest| rest.strip_suffix(stop.suffix.as_str()))
                && plain_name(name)
                && !names.iter().any(|known| known == name)
                && names.len() < NAMES_LIMIT
            {
                names.push(name.to_owned());
            }
        }
    }
    names
}

/// The last lines of `output`, at most [`TAIL_LINES`] lines and about [`TAIL_BYTES`] bytes.
pub fn tail(output: &str) -> String {
    let plain = crate::steps::strip_colors(output);
    let lines: Vec<&str> = plain.lines().collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut used = 0;
    for line in lines.iter().rev().take(TAIL_LINES) {
        if used + line.len() > TAIL_BYTES && !kept.is_empty() {
            break;
        }
        used += line.len() + 1;
        kept.push(line);
    }
    kept.reverse();
    let mut text = kept.join("\n");
    if text.len() > TAIL_BYTES {
        let mut cut = text.len() - TAIL_BYTES;
        while !text.is_char_boundary(cut) {
            cut += 1;
        }
        text = text[cut..].to_owned();
    }
    text
}

/// Saves the failed commands of `step` on `tree`. Each save replaces the last record. A
/// failed write keeps no record, so no old one stays.
pub fn save(run_dir: &Path, step: &str, tree: Option<&str>, failed: &[Failed]) {
    if failed.is_empty() {
        return;
    }
    let record = json!({
        "schema": SCHEMA,
        "step": step,
        "tree": tree,
        "commands": failed.iter().map(|failed| {
            let mut entry = json!({
                "command": failed.command,
                "exit": failed.exit,
                "tests": failed.tests,
                "tail": failed.tail,
            });
            if !failed.targets.is_empty() {
                entry["targets"] = failed.targets.iter().map(|test| json!({
                    "target": test.target,
                    "name": test.name,
                })).collect();
            }
            entry
        }).collect::<Vec<_>>(),
    });
    let path = run_dir.join(FILE);
    if adlc_evidence::write_atomic(&path, format!("{record}\n").as_bytes()).is_err() {
        let _ = std::fs::remove_file(&path);
    }
}

/// The saved record, when it is readable and of this schema.
pub fn last(run_dir: &Path) -> Option<Value> {
    let path = run_dir.join(FILE);
    if !std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
        return None;
    }
    let record: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (record["schema"] == SCHEMA).then_some(record)
}

/// The saved failure of `command` in a failed-test `record`, for an unchanged repeat.
pub fn recorded_failure(record: &Value, command: &str) -> Option<Failed> {
    let entry = record["commands"]
        .as_array()?
        .iter()
        .find(|entry| entry["command"].as_str() == Some(command))?;
    let exit = entry["exit"].as_str()?.to_owned();
    let tests = entry["tests"]
        .as_array()?
        .iter()
        .map(|test| test.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    let tail = entry["tail"].as_str()?.to_owned();
    let targets = entry["targets"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    Some(crate::test_targets::FailedTest {
                        target: item["target"].as_str()?.to_owned(),
                        name: item["name"].as_str()?.to_owned(),
                    })
                })
                .collect::<Option<Vec<_>>>()
        })
        .unwrap_or(Some(Vec::new()))?;
    Some(Failed {
        command: command.to_owned(),
        exit,
        tests,
        targets,
        tail,
    })
}

/// Removes the failed-test record of an earlier check.
pub fn clear(run_dir: &Path) -> Result<(), crate::PackError> {
    match std::fs::remove_file(run_dir.join(FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(crate::PackError::new(
            format!("Cannot remove the old {FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )),
    }
}

/// One failed test command of a failed-test record that ADLC can rerun alone, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedRerun {
    /// The failed command that the record names.
    pub command: String,
    /// The command that reruns only the named failed tests of `command`.
    pub rerun: String,
    /// The failed tests that `rerun` runs, in record order, each once.
    pub tests: Vec<String>,
}

/// The command that reruns only `names` of `command`, alone, with the same form as `build`
/// names its failed tests (contract §11.1, "Rerun of failed tests by name"). `None` when
/// `command` is not a Cargo test command that ADLC can rerun, or when a name is not a
/// libtest test name.
pub(crate) fn named_rerun(command: &str, names: &[String]) -> Option<String> {
    let mut unique: Vec<String> = Vec::new();
    for name in names {
        if !plain_name(name) {
            return None;
        }
        if !unique.iter().any(|known| known == name) {
            unique.push(name.clone());
        }
    }
    crate::test_targets::cargo_rerun_named(command, &unique)
}

/// The command that reruns only the failed tests `tests`, with a nextest filterset when
/// `command` is a nextest command, else by name as cargo test does.
pub(crate) fn named_rerun_tests(
    command: &str,
    tests: &[crate::test_targets::FailedTest],
) -> Option<String> {
    if crate::nextest::is_nextest_run(command) {
        return crate::nextest::rerun_command(command, tests);
    }
    let mut unique: Vec<String> = Vec::new();
    for test in tests {
        if !plain_name(&test.name) {
            return None;
        }
        if !unique.contains(&test.name) {
            unique.push(test.name.clone());
        }
    }
    crate::test_targets::cargo_rerun_named(command, &unique)
}

/// The failed test commands of a failed-test `record` of `step` that ADLC can rerun
/// alone, each with the command that reruns only its named failed tests (contract §6,
/// "`build` and `static-checks`: the named failed tests first on a retry"). Empty when the record is of another
/// step, names no such tests, or names only tests that failed at `test-first` (`before`),
/// which stay a failure for the owner ("Tests that failed before the change").
pub fn named_reruns(record: &Value, step: &str, before: &[String]) -> Vec<NamedRerun> {
    if record["step"] != step {
        return Vec::new();
    }
    let Some(commands) = record["commands"].as_array() else {
        return Vec::new();
    };
    let mut reruns: Vec<NamedRerun> = Vec::new();
    let mut tests: Vec<String> = Vec::new();
    for entry in commands {
        let Some(command) = entry["command"].as_str() else {
            continue;
        };
        if crate::nextest::is_nextest_run(command) {
            let Some(items) = entry["targets"].as_array() else {
                continue;
            };
            let Some(recorded) = items
                .iter()
                .map(|item| {
                    Some(crate::test_targets::FailedTest {
                        target: item["target"].as_str()?.to_owned(),
                        name: item["name"].as_str()?.to_owned(),
                    })
                })
                .collect::<Option<Vec<_>>>()
                .filter(|items| !items.is_empty())
            else {
                continue;
            };
            let mut unique: Vec<crate::test_targets::FailedTest> = Vec::new();
            let mut names: Vec<String> = Vec::new();
            for test in recorded {
                if !plain_name(&test.name) {
                    unique.clear();
                    break;
                }
                if !unique.contains(&test) {
                    if !names.contains(&test.name) {
                        names.push(test.name.clone());
                    }
                    unique.push(test);
                }
            }
            if unique.is_empty() {
                continue;
            }
            let Some(rerun) = crate::nextest::rerun_command(command, &unique) else {
                continue;
            };
            tests.extend(names.iter().cloned());
            reruns.push(NamedRerun {
                command: command.to_owned(),
                rerun,
                tests: names,
            });
            continue;
        }
        let Some(names) = entry["tests"].as_array() else {
            continue;
        };
        let Some(names) = names
            .iter()
            .map(|test| {
                test.as_str()
                    .filter(|name| plain_name(name))
                    .map(str::to_owned)
            })
            .collect::<Option<Vec<String>>>()
            .filter(|names| !names.is_empty())
        else {
            continue;
        };
        let mut unique: Vec<String> = Vec::new();
        for name in names {
            if !unique.contains(&name) {
                unique.push(name);
            }
        }
        let Some(rerun) = named_rerun(command, &unique) else {
            continue;
        };
        tests.extend(unique.iter().cloned());
        reruns.push(NamedRerun {
            command: command.to_owned(),
            rerun,
            tests: unique,
        });
    }
    if tests.is_empty() || tests.iter().all(|name| before.contains(name)) {
        return Vec::new();
    }
    reruns
}

fn backticked(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the run knows about `names` on the run base: the tests that also failed at
/// `test-first`, before the change, and the result of the base test run. `None` when the run
/// has neither record.
pub fn base_result(run_dir: &Path, names: &[String]) -> Option<String> {
    let mut lines = Vec::new();
    if let Some(before) = crate::test_failure::before_change(run_dir) {
        let known = before.names();
        let (also, new): (Vec<String>, Vec<String>) =
            names.iter().cloned().partition(|name| known.contains(name));
        if !also.is_empty() {
            lines.push(format!(
                "Base failure: tests named {} also failed at test-first, before the change. ADLC compares names only, so a test of the same name in another target counts too.",
                backticked(&also)
            ));
        }
        if !new.is_empty() && !also.is_empty() {
            lines.push(format!(
                "The failed tests {} passed at test-first or did not run there.",
                backticked(&new)
            ));
        }
    }
    if let Some(base) = std::fs::read(run_dir.join("base-tests.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .filter(|base| base["schema"] == "adlc.base-tests/1")
    {
        let command = base["command"].as_str().unwrap_or("the test command");
        let commit: String = base["commit"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(12)
            .collect();
        let text = match base["outcome"].as_str() {
            Some("passed") => format!("passed on the run base {commit}"),
            Some("failed") => {
                let targets: Vec<String> = base["failed"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|target| target.as_str())
                    .filter(|target| crate::test_failure::target_name(target))
                    .map(str::to_owned)
                    .collect();
                if targets.is_empty() {
                    format!("failed on the run base {commit} and named no failed test target")
                } else {
                    format!(
                        "failed on the run base {commit} in the test targets {}",
                        backticked(&targets)
                    )
                }
            }
            _ => format!("stopped before it ended on the run base {commit}"),
        };
        if !command.contains('`') && !command.chars().any(char::is_control) {
            lines.push(format!("Base test run: `{command}` {text}."));
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Whether every one of `names` also failed at `test-first`, before the change.
pub fn all_failed_before(run_dir: &Path, names: &[String]) -> bool {
    !names.is_empty()
        && crate::test_failure::before_change(run_dir)
            .is_some_and(|before| names.iter().all(|name| before.names().contains(name)))
}

/// The lines that a refusal adds for the failed commands: the failed tests of each, where
/// the record is, and the base result of the tests.
pub fn refusal_text(run_dir: &Path, failed: &[Failed]) -> String {
    let mut lines = Vec::new();
    let mut all = Vec::new();
    for failed in failed {
        if failed.tests.is_empty() {
            lines.push(format!(
                "`{}` failed with {}; its output names no failed test that ADLC can read.",
                failed.command, failed.exit
            ));
        } else {
            let shown = if failed.targets.is_empty() {
                backticked(&failed.tests)
            } else {
                failed
                    .targets
                    .iter()
                    .map(|test| format!("`{}` in `{}`", test.name, test.target))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            lines.push(format!("Failed tests of `{}`: {shown}.", failed.command));
            all.extend(failed.tests.iter().cloned());
        }
    }
    lines.push(format!(
        "ADLC saved the failed tests and the end of the output in {FILE} in the run folder."
    ));
    if let Some(base) = base_result(run_dir, &all) {
        lines.push(base);
    }
    lines.join("\n")
}

/// The next action for failed tests that also failed before the change.
pub const BASE_FAILURE_NEXT: &str = " For each base failure above, first check that the change does not cause it. If it does not, do not change or skip that test: fix it on the base branch in a separate pull request, or tell the owner so they can record it as a known base failure. No answer makes the step pass without its tests.";

#[cfg(test)]
mod tests {
    use super::*;

    /// Each row: output, the names that the record keeps, and whether the last line of the
    /// output is in the tail.
    #[test]
    fn the_failed_test_record_names_only_failed_test_lines() {
        let rows: &[(&str, &[&str])] = &[
            (
                "running 3 tests\ntest a::one ... ok\ntest a::two ... FAILED\ntest b ... FAILED\n",
                &["a::two", "b"],
            ),
            // pytest's line has no prefix, so it counts only for a command that runs pytest.
            ("tests/test_a.py::test_one FAILED\n", &[]),
            ("test a ... FAILED\ntest a ... FAILED\n", &["a"]),
            ("test bad`name ... FAILED\n", &[]),
            ("\u{1b}[31mtest c ... FAILED\u{1b}[0m\n", &["c"]),
            ("error: could not compile\n", &[]),
            ("test d ... ok\n", &[]),
        ];
        for (output, expected) in rows {
            let failed = Failed::of("cargo test", "exit code 101", output);
            assert_eq!(failed.tests, *expected, "{output:?}");
            let last = crate::steps::strip_colors(output)
                .lines()
                .last()
                .unwrap_or_default()
                .to_owned();
            assert!(failed.tail.ends_with(&last), "{output:?}");
        }
        // Each row: the command, its output and the names that the record keeps.
        let commands: &[(&str, &str, &[&str])] = &[
            (
                "python3 -m pytest -v",
                "tests/test_a.py::test_one PASSED\ntests/test_a.py::test_two[1-2] FAILED\n",
                &["tests/test_a.py::test_two[1-2]"],
            ),
            (
                "uv run pytest -v && cargo test",
                "tests/test_a.py::test_two FAILED\n",
                &[],
            ),
            ("./run-tests", "tests/test_a.py::test_two FAILED\n", &[]),
            ("./run-tests", "test a::two ... FAILED\n", &["a::two"]),
            ("cargo test", "test a::two ... FAILED\n", &["a::two"]),
            // Vitest failure headers: plain, with a project, coloured and with a turbo prefix.
            (
                "pnpm vitest run",
                " FAIL  src/a.test.ts > math > adds\n",
                &["src/a.test.ts > math > adds"],
            ),
            (
                "pnpm vitest run",
                " FAIL  [unit]  src/a.test.ts > math > adds\n FAIL  |web| src/b.spec.tsx > renders\n",
                &["src/a.test.ts > math > adds", "src/b.spec.tsx > renders"],
            ),
            (
                "npm test",
                "\u{1b}[41m FAIL \u{1b}[49m \u{1b}[2msrc/\u{1b}[22ma.test.ts\u{1b}[2m > \u{1b}[22madds\n",
                &["src/a.test.ts > adds"],
            ),
            (
                "pnpm run test:affected",
                "@acme/web:test:  FAIL  src/a.test.ts > math > adds\nweb:test:  FAIL  [unit]  src/c.test.ts > c\n",
                &["src/a.test.ts > math > adds", "src/c.test.ts > c"],
            ),
            // A header without ` > ` or without a test file names none.
            ("pnpm vitest run", " FAIL  src/a.test.ts\n", &[]),
            ("pnpm vitest run", " FAIL  src/a.ts > math > adds\n", &[]),
            ("npx jest", "FAIL src/a.test.ts\n", &[]),
        ];
        for (command, output, expected) in commands {
            let failed = Failed::of(command, "exit code 1", output);
            assert_eq!(failed.tests, *expected, "{command}: {output:?}");
        }
        let nextest = [
            r#"{"type":"suite","event":"started","test_count":1,"nextest":{"crate":"demo","test_binary":"demo","kind":"lib"}}"#,
            r#"{"type":"test","event":"started","name":"demo::demo$lib_fail"}"#,
            r#"{"type":"test","event":"failed","name":"demo::demo$lib_fail","exec_time":0.1,"stdout":"boom"}"#,
            r#"{"type":"suite","event":"failed","passed":0,"failed":1,"ignored":0,"measured":0,"filtered_out":0,"exec_time":0.1,"nextest":{"crate":"demo","test_binary":"demo","kind":"lib"}}"#,
        ]
        .join("\n");
        let failed = Failed::of("cargo nextest run --offline", "exit code 101", &nextest);
        assert_eq!(failed.tests, ["lib_fail"]);
        assert_eq!(
            failed.targets,
            [crate::test_targets::FailedTest {
                target: "-p demo --lib".into(),
                name: "lib_fail".into(),
            }]
        );
        let unreadable = Failed::of(
            "cargo nextest run --offline",
            "exit code 101",
            "FAIL [ 0.1s] demo lib_fail\n",
        );
        assert!(unreadable.tests.is_empty());
        assert!(unreadable.targets.is_empty());
        let long: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let kept = tail(&long);
        assert_eq!(kept.lines().count(), TAIL_LINES);
        assert!(kept.ends_with("line 99"));
    }

    /// Each row: the tests that failed at test-first, the failed tests now, and the base
    /// failure line that the refusal shows, or none.
    #[test]
    fn a_failed_test_that_failed_before_the_change_is_a_base_failure() {
        let rows: &[(&[&str], &[&str], Option<&str>)] = &[
            (
                &["a"],
                &["a"],
                Some("Base failure: tests named `a` also failed"),
            ),
            (&["a"], &["b"], None),
            (&[], &["a"], None),
            (&["a", "c"], &["a", "b"], Some("`b` passed at test-first")),
        ];
        for (before, now, line) in rows {
            let dir = adlc_conformance::fixture::Scratch::temp("failed-tests-base");
            if !before.is_empty() {
                let record = crate::test_failure::BeforeChange {
                    tests: before
                        .iter()
                        .map(|name| (None, (*name).to_owned()))
                        .collect(),
                };
                crate::test_failure::save_before(&dir, &record).expect("save");
            }
            let now: Vec<String> = now.iter().map(|name| (*name).to_owned()).collect();
            let text = base_result(&dir, &now).unwrap_or_default();
            match line {
                Some(line) => assert!(text.contains(line), "{before:?} {now:?}: {text}"),
                None => assert!(!text.contains("Base failure"), "{before:?} {now:?}: {text}"),
            }
            assert_eq!(
                all_failed_before(&dir, &now),
                !before.is_empty() && now.iter().all(|name| before.contains(&name.as_str()))
            );
        }
    }
}
