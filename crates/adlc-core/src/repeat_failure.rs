//! A check that fails the same way again on an unchanged checkout (contract §7.2, "Rules for
//! `done`: an unchanged repeat" and "Rules for `done`: a repeat after a retry").
//!
//! The owner's `retry` runs the checks again. When they fail with the same tests on the same
//! checkout and run base, more tries cannot help: only a change of the tree or the base can. So
//! the core asks the owner at once, and says what it found with local git: the default-branch
//! commit that changed the files of the failed tests after the run base, and whether a move onto
//! a newer base is possible now.

use crate::{
    base_move,
    engine::handover,
    git::Repo,
    state::{RefusalFacts, RunState},
};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The failure that the owner's last `retry` at a step answered (run state `retried`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Retried {
    pub step: String,
    /// The checkout of the failure: HEAD and the Git-visible working tree.
    pub checkout: String,
    /// The run base of the failure.
    pub base: String,
    /// The trace cause of the failure, such as `test-failed`.
    pub cause: String,
    /// The failed tests, sorted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<String>,
    /// The digest of the local ignored files of the failure. `None` when the core could not
    /// read them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored: Option<String>,
}

/// The most files of failed tests that the commit search reads.
const FILES_LIMIT: usize = 64;
/// The most failed tests whose name the file search looks for.
const NAMES_LIMIT: usize = 10;
/// A test name that more files than this hold names no file.
const FILES_PER_NAME: usize = 8;

fn sorted(tests: &[String]) -> Vec<String> {
    let mut tests = tests.to_vec();
    tests.sort();
    tests.dedup();
    tests
}

/// The failure that the owner's `retry` at `step` answers: the saved counted refusal of the
/// step, when its cause depends only on the checkout.
pub(crate) fn on_retry(st: &RunState, run_dir: &Path, step: &str) -> Option<Retried> {
    let saved = st
        .counted_refusal
        .as_ref()
        .filter(|saved| saved.step == step)?;
    let facts = saved.facts.as_ref()?;
    let cause = facts
        .cause
        .as_deref()
        .filter(|cause| handover::REPEAT_CAUSES.contains(cause))?;
    Some(Retried {
        step: step.to_owned(),
        checkout: facts.tree.clone()?,
        base: adlc_packs::changes::base(run_dir).ok()?,
        cause: cause.to_owned(),
        tests: sorted(&facts.tests),
        ignored: facts.ignored.clone(),
    })
}

/// Whether the local ignored files at `top` are the same as when the core refused the failure
/// that the owner retried. The checks of this `done` have not run yet, so their own output is
/// the same as at that failure. A change, or a digest that the core cannot read, means that
/// a new failure does not repeat the retried one.
pub(crate) fn same_ignored(retried: &Retried, top: &Path, run_dir: &Path) -> bool {
    retried.ignored.is_some() && retried.ignored == handover::ignored_digest(top, run_dir)
}

/// Whether the failure with `facts` at `step` repeats the failure that the owner retried: the
/// same cause and the same failed tests, on the same checkout and run base.
pub(crate) fn repeats(retried: &Retried, run_dir: &Path, step: &str, facts: &RefusalFacts) -> bool {
    retried.step == step
        && facts.cause.as_deref() == Some(retried.cause.as_str())
        && facts.tree.as_deref() == Some(retried.checkout.as_str())
        && sorted(&facts.tests) == retried.tests
        && adlc_packs::changes::base(run_dir).is_ok_and(|base| base == retried.base)
}

/// Trusted git output in `top`, trimmed, when git succeeds.
fn git(top: &Path, args: &[&str]) -> Option<String> {
    let mut command = adlc_evidence::git_read_command(top).ok()?;
    command.args(args);
    let out = adlc_evidence::git_output(&mut command, &[]).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A text that fits on one line in backticks.
fn plain(text: &str, most: usize) -> bool {
    !text.is_empty()
        && text.len() <= most
        && !text.contains('`')
        && !text.chars().any(char::is_control)
}

/// The tracked files that a failed test command or a failed test names, from the failed-test
/// record of `step` on the current HEAD (contract §7.2, "Rules for `done`: a repeat after a
/// retry"):
///
/// - each word of a failed command that is a tracked file or folder;
/// - for a Cargo `--test <name>`, the target files `tests/<name>.rs` and `tests/<name>/`;
/// - each tracked file that holds the last part of a failed test's name as a whole word, when
///   at most [`FILES_PER_NAME`] files hold it.
pub(crate) fn failed_test_files(top: &Path, run_dir: &Path, step: &str) -> Vec<String> {
    let Some(record) = adlc_packs::failed_tests::last(run_dir) else {
        return Vec::new();
    };
    let head = git(top, &["rev-parse", "--verify", "-q", "HEAD^{tree}"]);
    if record["step"] != step || head.is_none() || record["tree"].as_str() != head.as_deref() {
        return Vec::new();
    }
    let mut files: Vec<String> = Vec::new();
    let mut add = |listed: Option<String>| {
        for file in listed.iter().flat_map(|listed| listed.lines()) {
            if files.len() < FILES_LIMIT && !files.iter().any(|known| known == file) {
                files.push(file.to_owned());
            }
        }
    };
    let commands = record["commands"].as_array().cloned().unwrap_or_default();
    let mut tracked: Option<Option<String>> = None;
    for command in &commands {
        let Some(text) = command["command"].as_str() else {
            continue;
        };
        let words: Vec<&str> = text.split_whitespace().collect();
        for (index, word) in words.iter().enumerate() {
            let word = word.trim_matches(['\'', '"']);
            let word = word.strip_prefix("./").unwrap_or(word);
            if word.starts_with('-') || word.contains("..") || !plain(word, 300) {
                continue;
            }
            if index > 0 && words[index - 1] == "--test" {
                // Trusted git reads pathspecs literally, so the core matches the target files.
                let tracked = tracked.get_or_insert_with(|| git(top, &["ls-files"]));
                let target = format!("tests/{word}.rs");
                let folder = format!("tests/{word}/");
                add(tracked.as_deref().map(|tracked| {
                    tracked
                        .lines()
                        .filter(|file| {
                            file.strip_suffix(&target)
                                .is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
                                || file
                                    .find(&folder)
                                    .is_some_and(|at| at == 0 || file.as_bytes()[at - 1] == b'/')
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                }));
            } else if index > 0 {
                add(git(top, &["ls-files", "--", word]));
            }
        }
    }
    let names = commands
        .iter()
        .flat_map(|command| command["tests"].as_array().cloned().unwrap_or_default())
        .filter_map(|name| name.as_str().map(str::to_owned))
        .take(NAMES_LIMIT);
    for name in names {
        let last = name.rsplit("::").next().unwrap_or_default();
        if last.len() < 3 || !last.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        let found = git(top, &["grep", "-l", "-w", "-F", "-e", last, "--"]);
        if found
            .as_deref()
            .is_some_and(|found| found.lines().count() <= FILES_PER_NAME)
        {
            add(found);
        }
    }
    files
}

/// The newest commit after `base` up to `tip` that changed one of `files`, with its subject.
pub(crate) fn changed_after(
    top: &Path,
    base: &str,
    tip: &str,
    files: &[String],
) -> Option<(String, String)> {
    if files.is_empty() {
        return None;
    }
    let range = format!("{base}..{tip}");
    let mut args = vec!["log", "-n", "1", "--format=%H%x1f%s", range.as_str(), "--"];
    // Trusted git reads each pathspec literally.
    args.extend(files.iter().map(String::as_str));
    let line = git(top, &args)?;
    let (commit, subject) = line.split_once('\u{1f}')?;
    adlc_evidence::object_id(commit).then(|| (commit.to_owned(), subject.to_owned()))
}

fn short(oid: &str) -> &str {
    &oid[..oid.len().min(12)]
}

/// The sentence that names the default-branch commit after the run base that changed the files
/// of the failed tests. `None` when the core knows no such files or no default branch.
pub(crate) fn commit_sentence(
    top: &Path,
    base: &str,
    tip: &str,
    tracking: &str,
    files: &[String],
) -> Option<String> {
    if files.is_empty() {
        return None;
    }
    let branch = tracking.strip_prefix("refs/remotes/").unwrap_or(tracking);
    Some(match changed_after(top, base, tip, files) {
        Some((commit, subject)) => {
            let subject = if plain(&subject, 120) {
                format!(" ({subject})")
            } else {
                String::new()
            };
            format!(
                "Commit `{}`{subject} on `{branch}` changed the files of the failed tests after the run base. The run does not hold it.",
                short(&commit)
            )
        }
        None => format!(
            "No commit on `{branch}` after the run base changed the files of the failed tests."
        ),
    })
}

/// The sentence that says whether the run can move onto a newer base now: the move's checks
/// pass, or the first of them that refuses. `check` is the result of the move checks.
pub(crate) fn move_sentence(check: Result<String, String>) -> String {
    match check {
        Ok(to) => format!(
            "A move onto the newer base `{}` is possible now: run `adlc-next move`.",
            short(&to)
        ),
        Err(message) => {
            let message = message.trim();
            let end = if message.ends_with(['.', '!', '?']) {
                ""
            } else {
                "."
            };
            format!(
                "A move onto a newer base is not possible now. The move checks refuse: {message}{end}"
            )
        }
    }
}

/// The sentence of a `build` blocker that asks for a fix on the default branch: the fix
/// reaches the run only by a move onto the newer base (contract §6, "Build failure: fix or
/// continue").
pub(crate) fn move_choice(run: &str) -> String {
    format!(
        "A fix on the default branch reaches this run only by a move onto the newer base: on the core's page in a chat (`confirm` kind `move`), or with `adlc-next move --run {run}`. The run then goes back to plan-approval."
    )
}

/// The next action of a repeat after a retry while the default branch is ahead of the run base
/// (contract §7.2, "Rules for `done`: a repeat after a retry").
pub(crate) const MOVE_NEXT: &str = "The default branch is ahead of the run base, and `retry` runs the checks again on the same base. A fix on the default branch reaches this run only by a move: ask the owner to move the run onto the newer base with the `confirm` action, kind `move`, or with `adlc-next move`.";

/// Whether the local tracking ref of origin's default branch holds commits after the run
/// base. It reads only local git, as the move does.
pub(crate) fn default_ahead(repo: &Repo, run_dir: &Path, st: &RunState) -> bool {
    default_tip(repo, run_dir, st).is_some_and(|(base, _, tip)| ahead(&repo.top, &base, &tip))
}

/// Whether `tip` holds `base` and at least one commit after it.
fn ahead(top: &Path, base: &str, tip: &str) -> bool {
    base != tip
        && git(top, &["merge-base", "--is-ancestor", base, tip]).is_some()
        && git(top, &["rev-list", "--count", &format!("{base}..{tip}")])
            .is_some_and(|count| count != "0")
}

/// The run base, the local tracking ref of origin's default branch and its tip.
fn default_tip(repo: &Repo, run_dir: &Path, st: &RunState) -> Option<(String, String, String)> {
    let signals = crate::signals::checked(&repo.top, run_dir, st).ok()?;
    let base = signals.base.clone()?;
    let (tracking, _) =
        crate::signals::default_branch(&repo.top, signals.base_ref.as_deref()?).ok()??;
    let tip = git(
        &repo.top,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("{tracking}^{{commit}}"),
        ],
    )?;
    Some((base, tracking, tip))
}

/// The sentences about the default branch and a move, for the handover of a repeat at `step`.
/// It reads only local git: the local tracking ref of origin's default branch, as the move does.
pub(crate) fn context(repo: &Repo, run_dir: &Path, st: &RunState, step: &str) -> String {
    let mut sentences = Vec::new();
    if let Some((base, tracking, tip)) = default_tip(repo, run_dir, st)
        && let Some(sentence) = commit_sentence(
            &repo.top,
            &base,
            &tip,
            &tracking,
            &failed_test_files(&repo.top, run_dir, step),
        )
    {
        sentences.push(sentence);
    }
    let check = base_move::prepare(repo, run_dir, st, false)
        .map(|plan| plan.to)
        .map_err(|refusal| refusal.message);
    sentences.push(move_sentence(check));
    sentences.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_in(top: &Path, args: &[&str]) -> String {
        crate::testutil::git(top, args).unwrap().trim().to_owned()
    }

    fn commit(top: &Path, path: &str, text: &str, subject: &str) -> String {
        let file = top.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        git_in(top, &["add", "--", path]);
        git_in(top, &["commit", "--quiet", "--no-gpg-sign", "-m", subject]);
        git_in(top, &["rev-parse", "HEAD"])
    }

    /// Each row: the commit on the default branch after the run base, and what the sentence
    /// says about it. A synthetic repository: the run base, then two commits on the default
    /// branch.
    #[test]
    fn a_repeat_names_the_default_branch_commit_and_whether_a_move_is_possible() {
        let top = crate::testutil::temp_repo("repeat-default-branch");
        let base = commit(
            &top,
            "tests/checkout.rs",
            "fn applies_discount() {}\n",
            "Base",
        );
        commit(&top, "src/other.rs", "fn other() {}\n", "Other change");
        let fix = commit(
            &top,
            "tests/checkout.rs",
            "fn applies_discount() { /* fixed */ }\n",
            "Fix the discount test",
        );
        let tip = git_in(&top, &["rev-parse", "HEAD"]);
        let tracking = "refs/remotes/origin/main";
        let files = |list: &[&str]| list.iter().map(|f| (*f).to_owned()).collect::<Vec<_>>();
        type Row<'a> = (&'a str, Vec<String>, Option<String>);
        let rows: [Row; 3] = [
            (
                "a commit changed the files",
                files(&["tests/checkout.rs"]),
                Some(format!(
                    "Commit `{}` (Fix the discount test) on `origin/main` changed the files of the failed tests after the run base. The run does not hold it.",
                    &fix[..12]
                )),
            ),
            (
                "no commit changed the files",
                files(&["tests/untouched.rs"]),
                Some(
                    "No commit on `origin/main` after the run base changed the files of the failed tests."
                        .into(),
                ),
            ),
            ("no known files", Vec::new(), None),
        ];
        for (label, files, expected) in rows {
            assert_eq!(
                commit_sentence(&top, &base, &tip, tracking, &files),
                expected,
                "{label}"
            );
        }
        // Each row: the failed command and tests of the failed-test record of `build` on HEAD,
        // and the files of the failed tests that the commit search reads.
        let run_dir = crate::testutil::temp_dir("repeat-run-dir");
        let head_tree = git_in(&top, &["rev-parse", "HEAD^{tree}"]);
        let rows: [(&str, &str, &[&str], &[&str]); 5] = [
            (
                "cargo target",
                "cargo test -p shop --test checkout",
                &[],
                &["tests/checkout.rs"],
            ),
            (
                "a path word",
                "./check src/other.rs",
                &[],
                &["src/other.rs"],
            ),
            (
                "a test name",
                "./check",
                &["checkout::applies_discount"],
                &["tests/checkout.rs"],
            ),
            ("an unknown name", "./check", &["absent_name"], &[]),
            ("a short name", "./check", &["ab"], &[]),
        ];
        for (label, command, tests, expected) in rows {
            adlc_packs::failed_tests::save(
                &run_dir,
                "build",
                Some(&head_tree),
                &[adlc_packs::failed_tests::Failed {
                    command: command.into(),
                    exit: "exit code 1".into(),
                    tests: tests.iter().map(|t| (*t).to_owned()).collect(),
                    targets: Vec::new(),
                    tail: String::new(),
                }],
            );
            assert_eq!(
                failed_test_files(&top, &run_dir, "build"),
                expected,
                "{label}"
            );
            assert!(
                failed_test_files(&top, &run_dir, "static-checks").is_empty(),
                "{label}"
            );
        }
        // Each row: the result of the move checks, and the sentence that says whether a move
        // is possible now.
        let to = "b".repeat(40);
        let rows = [
            (
                Ok(to.clone()),
                "You can move the run onto the newer base `bbbbbbbbbbbb` now. Ask the agent to move it.",
            ),
            (
                Err("The run base 0123456789ab is already the tip of refs/remotes/origin/main. Nothing can move.".into()),
                "A move onto a newer base is not possible now. The move checks refuse: The run base 0123456789ab is already the tip of refs/remotes/origin/main. Nothing can move.",
            ),
            (
                Err("This checkout is not on the run's branch".into()),
                "A move onto a newer base is not possible now. The move checks refuse: This checkout is not on the run's branch.",
            ),
        ];
        for (check, expected) in rows {
            assert_eq!(move_sentence(check), expected);
        }
        let choice = move_choice("T-example");
        assert_eq!(
            choice,
            "A fix on the default branch reaches this run only when you move the run onto the newer base. Ask the agent to move it. The run then goes back to plan approval."
        );
        assert!(!choice.contains("adlc-next "), "{choice}");
        assert!(!choice.contains("`confirm` kind"), "{choice}");
        assert!(MOVE_NEXT.contains("adlc-next move"), "{MOVE_NEXT}");
        assert!(MOVE_NEXT.contains("kind `move`"), "{MOVE_NEXT}");
        // Each row: the run base, the tip of the default branch, and whether the default
        // branch is ahead of the run base, so that the next action of a repeat names the move.
        let rows = [
            ("the default branch moved on", &base, &tip, true),
            ("the run base is the tip", &tip, &tip, false),
            ("the tip is behind the run base", &tip, &base, false),
        ];
        for (label, from, to, expected) in rows {
            assert_eq!(ahead(&top, from, to), expected, "{label}");
        }
    }
}
