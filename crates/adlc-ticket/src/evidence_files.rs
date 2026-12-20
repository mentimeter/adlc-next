//! The plan rules against evidence files (contract §4, "No evidence files").
//!
//! A run saves no evidence files, such as screenshots, recordings or logs that show a result.
//! The core's own records are the only records of a run. So the plan rules refuse:
//!
//! - a check that only lists or tests a file that the run writes, with `ls`, `stat`, `test` or
//!   `[`: it passes once the file exists, so it proves nothing about the behaviour;
//! - a changed path that is or lies in a folder named `evidence`, under `### Changes` or in the ticket's `scope`.
//!   A folder in which git tracks a file other than an image, a recording or a document is a
//!   folder of the product, and the rule skips it. Evidence that another agent lifecycle
//!   committed does not make a folder a product folder.

use crate::{Problem, program, spec::Spec};
use serde_json::Value;
use std::path::Path;

/// The `test` operators that only ask whether a file exists or what kind it is.
const FILE_TESTS: &[&str] = &[
    "-e", "-f", "-d", "-s", "-r", "-w", "-x", "-L", "-h", "-p", "-S", "-b", "-c", "-g", "-u", "-k",
    "-O", "-G", "-N",
];

/// The problems of the plan's checks and changed paths.
pub(crate) fn check(top: &Path, spec: &Spec, ticket: Option<&Value>) -> Vec<Problem> {
    let scope: Vec<&str> = ticket
        .and_then(|ticket| ticket["scope"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let changed: Vec<String> = spec
        .changed_files()
        .into_iter()
        .map(|(_, path)| path)
        .collect();
    let mut problems = Vec::new();
    for check in spec.checks() {
        let Some(path) = file_only_operands(&check.command).and_then(|operands| {
            operands
                .into_iter()
                .find(|path| run_writes(top, path, &changed, &scope))
        }) else {
            continue;
        };
        problems.push(crate::spec::problem(
            Some(check.line),
            format!(
                "Check {} only lists or tests `{path}`, a file that this run writes. It passes once the file exists, so it proves nothing about the behaviour.",
                check.number
            ),
            format!(
                "Replace Check {}: `{}` with a command that runs the behaviour of Done-when line {}, such as a test. Plan no evidence files. Then call done.",
                check.number, check.command, check.number
            ),
        ));
    }
    let tracked = |path: &str| evidence_folder(path).is_some_and(|folder| tracks(top, folder));
    for (line, path) in spec.changed_files() {
        if evidence_path(&path) && !tracked(&path) {
            problems.push(crate::spec::problem(
                Some(line),
                evidence_message(&path),
                format!("Remove `{path}` from ### Changes. {EVIDENCE_NEXT}"),
            ));
        }
    }
    for path in scope
        .into_iter()
        .filter(|path| evidence_path(path) && !tracked(path))
    {
        problems.push(Problem {
            file: "ticket.json",
            line: None,
            message: evidence_message(path),
            next: format!("Remove `{path}` from the ticket's scope. {EVIDENCE_NEXT}"),
        });
    }
    problems
}

const EVIDENCE_NEXT: &str =
    "Report what a check showed in the done report instead, then call done.";

fn evidence_message(path: &str) -> String {
    format!(
        "The plan names `{path}`, a path in a folder for evidence files. A run saves no evidence files, such as screenshots, recordings or logs; the core keeps the run's records."
    )
}

/// Whether `path` is or lies in a folder named `evidence`, in any letter case.
fn evidence_path(path: &str) -> bool {
    path.split('/')
        .any(|part| part.eq_ignore_ascii_case("evidence"))
}

/// The part of `path` up to and with its first folder named `evidence`.
fn evidence_folder(path: &str) -> Option<&str> {
    let mut end = 0;
    for part in path.split('/') {
        end += part.len();
        if part.eq_ignore_ascii_case("evidence") {
            return Some(&path[..end]);
        }
        end += 1;
    }
    None
}

/// The file name endings of images, recordings and documents, in lower case. Another agent
/// lifecycle commits such files as evidence, so they do not make a folder a product folder.
const EVIDENCE_KINDS: &[&str] = &[
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".tif", ".tiff", ".avif", ".heic", ".svg",
    ".mp4", ".mov", ".webm", ".mkv", ".avi", ".md", ".markdown", ".txt", ".log", ".pdf", ".html",
    ".htm", ".rst", ".adoc",
];

/// Whether `path` names an image, a recording or a document.
fn evidence_kind(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    EVIDENCE_KINDS.iter().any(|end| lower.ends_with(end))
}

/// Whether git tracks a file in `folder` of the repository at `top` that is not an image, a
/// recording or a document. A git that cannot answer counts as no such file, so the rule refuses.
fn tracks(top: &Path, folder: &str) -> bool {
    let Ok(reader) = adlc_evidence::GitReader::open(top) else {
        return false;
    };
    let mut command = reader.command();
    command.args(["ls-files", "-z", "--", folder]);
    adlc_evidence::git_output(&mut command, &[]).is_ok_and(|output| {
        output.status.success()
            && output
                .stdout
                .split(|byte| *byte == 0)
                .filter(|path| !path.is_empty())
                .any(|path| !evidence_kind(&String::from_utf8_lossy(path)))
    })
}

/// The file operands of a check that only lists or tests files: `ls`, `stat`, or `test` and
/// `[` with one file operator. `None` for any other check.
fn file_only_operands(command: &str) -> Option<Vec<String>> {
    let words = program::words(command).ok()?;
    let mut words = words
        .into_iter()
        .skip_while(|word| word.assignment_ok)
        .map(|word| word.text);
    let program = words.next()?;
    let name = program.rsplit('/').next().unwrap_or(&program).to_owned();
    let mut args: Vec<String> = words.collect();
    match name.as_str() {
        "ls" | "stat" => {
            let operands: Vec<String> = args
                .into_iter()
                .filter(|arg| !arg.starts_with('-') && !arg.contains('%'))
                .collect();
            (!operands.is_empty()).then_some(operands)
        }
        "test" | "[" => {
            if name == "[" {
                (args.last().map(String::as_str) == Some("]")).then(|| args.pop())?;
            }
            if args.first().map(String::as_str) == Some("!") {
                args.remove(0);
            }
            match args.as_slice() {
                [operator, path] if FILE_TESTS.contains(&operator.as_str()) => {
                    Some(vec![path.clone()])
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Whether the run writes `path`: the plan names it under `### Changes` or in `scope`, or it
/// does not exist yet.
fn run_writes(top: &Path, path: &str, changed: &[String], scope: &[&str]) -> bool {
    let path = path.trim_start_matches("./");
    let under = |entry: &str| {
        let entry = entry.trim_end_matches('/');
        !entry.is_empty()
            && (path == entry
                || path
                    .strip_prefix(entry)
                    .is_some_and(|rest| rest.starts_with('/')))
    };
    let in_scope = |entry: &&str| {
        // A glob such as `src/**` covers the folder before its first glob character.
        let fixed = entry.split(['*', '?', '[', '{']).next().unwrap_or_default();
        if fixed.len() < entry.len() {
            !fixed.is_empty() && path.starts_with(fixed)
        } else {
            under(entry)
        }
    };
    changed.iter().any(|entry| under(entry))
        || scope.iter().any(in_scope)
        || !top.join(path).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_only_checks_and_evidence_paths() {
        // Command, the file operands of a check that only lists or tests files.
        for (command, operands) in [
            (
                "ls .omo/evidence/run/a.png",
                Some(vec![".omo/evidence/run/a.png"]),
            ),
            (
                "ls -la out/a.md out/b.md",
                Some(vec!["out/a.md", "out/b.md"]),
            ),
            ("/bin/ls out/a.md", Some(vec!["out/a.md"])),
            ("LC_ALL=C stat -c %s out/a.md", Some(vec!["out/a.md"])),
            ("test -f out/a.md", Some(vec!["out/a.md"])),
            ("test ! -e out/a.md", Some(vec!["out/a.md"])),
            ("[ -s out/a.md ]", Some(vec!["out/a.md"])),
            ("[ -s out/a.md", None),
            ("test a = b", None),
            ("ls", None),
            ("cargo test", None),
            ("npm test -- out/a.md", None),
        ] {
            let expected = operands.map(|list| list.into_iter().map(String::from).collect());
            assert_eq!(file_only_operands(command), expected, "{command}");
        }
        // Path, whether it lies in a folder for evidence files.
        for (path, evidence) in [
            (".omo/evidence/run/", true),
            (".omo/Evidence/run/a.png", true),
            ("evidence/a.md", true),
            ("src/evidence.rs", false),
            ("crates/adlc-evidence/src/lib.rs", false),
            ("docs/evidence", true),
        ] {
            assert_eq!(evidence_path(path), evidence, "{path}");
            assert_eq!(evidence_folder(path).is_some(), evidence, "{path}");
        }
        assert_eq!(
            evidence_folder(".omo/Evidence/run/a.png"),
            Some(".omo/Evidence")
        );
        // Tracked path, whether it is an image, a recording or a document.
        for (path, kind) in [
            (".omo/evidence/run/a.PNG", true),
            (".omo/evidence/run/a.webm", true),
            (".omo/evidence/run/report.md", true),
            (".omo/evidence/run/run.log", true),
            ("src/evidence/mod.rs", false),
            ("conformance/vectors/evidence/rows.jsonl", false),
            ("src/evidence/Makefile", false),
        ] {
            assert_eq!(evidence_kind(path), kind, "{path}");
        }
    }
}
