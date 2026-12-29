//! The commit subject rules of a run (contract §6, "`pull-request`: the title and commit
//! subjects"): the owner's `commit.subjectRule`, which the agent applies, and the repository's
//! `commit.subjectPattern`, which ADLC checks before a commit leaves the machine. The
//! commits that ADLC wrote itself do not count, one by one.
use crate::{refusal::Refusal, settings::Settings, state::RunState};
use std::collections::BTreeSet;
use std::path::Path;

/// The refusal code when a commit of the run breaks the repository's pattern or the plan
/// commit subject rule.
pub(crate) const REFUSAL: &str = "commit-subject";

/// The most commits that a refusal names.
const MAX_NAMED: usize = 10;

/// The required subject prefix for commits that change only the run folder's plan files.
const PLAN_SUBJECT_PREFIX: &str = "chore(plan): ";

/// A canonical plan commit subject, used to check whether a repository's `commit.subjectPattern`
/// accepts `chore(plan): …`.
const PLAN_SUBJECT_EXAMPLE: &str = "chore(plan): update plan files";

/// The run folder's plan files. A commit that changes only these files must use a
/// `chore(plan): …` subject when the repository's pattern allows it.
const PLAN_FILES: &[&str] = &["ticket.json", "spec.md", "questions.json", "practices.json"];

/// The repository's `commit.subjectPattern`, from the config of the run base. A pattern that
/// does not compile refuses.
pub(crate) fn pattern(top: &Path, dir: &Path) -> Result<Option<regex::Regex>, Refusal> {
    let config = crate::pull_request_step::guide::base_config(top, dir)?;
    let Some(text) = config
        .as_ref()
        .map(adlc_paths::config::commit_subject_pattern)
        .transpose()
        .map_err(|error| {
            Refusal::new(
                "config",
                error.message,
                "Fix .adlc/config.json on the base branch, then retry.",
            )
        })?
        .flatten()
    else {
        return Ok(None);
    };
    regex::Regex::new(&text).map(Some).map_err(|_| {
        Refusal::new(
            "config",
            ".adlc/config.json: commit.subjectPattern is not a valid regular expression.",
            "Fix it on the base branch, or remove it.",
        )
    })
}

/// The lines after the commit subject line: the repository's pattern, then the owner's rule.
/// Empty when neither is set. The pattern wins over the rule.
pub(crate) fn lines(top: &Path, dir: &Path, settings: &Settings) -> String {
    let mut text = String::new();
    if let Ok(Some(pattern)) = pattern(top, dir) {
        text.push_str(&format!(
            "\nCommit subject pattern: each commit subject must match the repository's commit.subjectPattern `{}`. Done refuses a commit that does not.",
            pattern.as_str()
        ));
    }
    if let Some(sentence) = crate::settings::commit_rule_sentence(&settings.commit_subject_rule) {
        text.push_str(&format!("\n{sentence}"));
    }
    text
}

fn git(top: &Path, args: &[&str]) -> Option<String> {
    let output =
        adlc_evidence::git_output(adlc_evidence::git_read_command(top).ok()?.args(args), &[])
            .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The commits that already left the machine or that a statement of the run covers: the
/// subject commit of each statement, the pushed run branch, the early draft and origin's
/// remote-tracking refs. A commit that git does not know is left out.
fn settled(top: &Path, dir: &Path, st: &RunState) -> Vec<String> {
    let mut commits: Vec<String> = adlc_evidence::read_chain(top, &st.run)
        .unwrap_or_default()
        .iter()
        .filter_map(|(_, bytes)| serde_json::from_slice::<adlc_evidence::Statement>(bytes).ok())
        .filter_map(|statement| {
            statement
                .subject
                .first()
                .map(|subject| subject.digest.git_commit.clone())
        })
        .collect();
    commits.extend(st.branch_pushed.clone());
    commits.extend(
        crate::pull_request_step::early_draft::stored(dir).and_then(|record| record.commit),
    );
    commits.retain(|commit| {
        crate::pull_request_step::valid_commit(commit)
            && git(top, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_some()
    });
    commits
}

/// Unsettled non-merge commits from the run base to `HEAD` that ADLC did not write itself,
/// as `(full id, short id, subject)`.
fn unsettled_commits(top: &Path, dir: &Path, st: &RunState) -> Vec<(String, String, String)> {
    let Ok(base) = adlc_packs::changes::base(dir) else {
        return Vec::new();
    };
    let settled = settled(top, dir, st);
    let reverted = revert_commits(dir);
    let mut args = vec![
        "log",
        "--no-merges",
        "--format=%H%x00%h%x00%s",
        "HEAD",
        "--not",
        "--remotes=origin",
        base.as_str(),
    ];
    args.extend(settled.iter().map(String::as_str));
    git(top, &args)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\0');
            Some((parts.next()?, parts.next()?, parts.next()?))
        })
        .filter(|(full, _, subject)| {
            !core_wrote(top, st.folder(), full, subject) && !reverted.wrote(top, full, subject)
        })
        .map(|(full, id, subject)| (full.to_owned(), id.to_owned(), subject.to_owned()))
        .collect()
}

/// The revert commits of the run: the commit ids that ADLC recorded, and the pending revert
/// records whose owner recovery commit ADLC accepts.
struct RevertCommits {
    recorded: BTreeSet<String>,
    pending: Vec<adlc_review::state::PendingRevert>,
}

impl RevertCommits {
    fn wrote(&self, top: &Path, commit: &str, subject: &str) -> bool {
        self.recorded.contains(commit)
            || subject == adlc_review::revert::MESSAGE
                && self
                    .pending
                    .iter()
                    .any(|pending| adlc_review::revert::owner_recovery_commit(top, commit, pending))
    }
}

fn revert_commits(dir: &Path) -> RevertCommits {
    let mut commits = RevertCommits {
        recorded: BTreeSet::new(),
        pending: Vec::new(),
    };
    for kind in [
        adlc_review::step::Kind::Review,
        adlc_review::step::Kind::SecondOpinion,
    ] {
        let Ok(Some(state)) = adlc_review::state::load_kind(dir, kind) else {
            continue;
        };
        for fix in state.reverted {
            if let Some(commit) = fix.commit {
                commits.recorded.insert(commit);
            }
        }
        if let Some(pending) = state.pending_revert {
            commits.pending.push(pending);
        }
    }
    commits
}

/// Whether `subject` is a valid plan commit subject: starts with `chore(plan): ` and has a
/// non-empty summary.
fn valid_plan_subject(subject: &str) -> bool {
    subject
        .strip_prefix(PLAN_SUBJECT_PREFIX)
        .is_some_and(|summary| !summary.trim().is_empty())
}

/// Whether `commit` has one parent, changes at least one file, and changes only the run
/// folder's plan files (`ticket.json`, `spec.md`, `questions.json`, `practices.json`).
fn is_plan_files_commit(top: &Path, folder: &str, commit: &str) -> bool {
    let Some(parents) = git(
        top,
        &[
            "rev-list",
            "--parents",
            "--max-count=1",
            "--end-of-options",
            commit,
        ],
    ) else {
        return false;
    };
    let [id, parent] = parents.trim().split(' ').collect::<Vec<_>>()[..] else {
        return false;
    };
    let Some(raw) = git(
        top,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--name-only",
            "--end-of-options",
            parent,
            id,
        ],
    ) else {
        return false;
    };
    let prefix = format!(".adlc/changes/{folder}/");
    let paths: Vec<&str> = raw.split('\0').filter(|path| !path.is_empty()).collect();
    !paths.is_empty()
        && paths.iter().all(|path| {
            path.strip_prefix(&prefix)
                .is_some_and(|name| PLAN_FILES.contains(&name))
        })
}

/// Whether ADLC wrote `commit` itself: it has the exact subject and the exact shape of a
/// commit that ADLC makes. A commit with such a subject and any other change is the
/// agent's, and so is any other commit.
///
/// - The record commit and the restore commit of the run record (contract §7.2), by
///   [`adlc_packs::changes::is_record_commit`].
/// - The commit of the plan files: one parent, and it changes only files inside the run's folder.
/// - The commit of the run fields: one parent, and it changes only the run's `ticket.json`.
fn core_wrote(top: &Path, folder: &str, commit: &str, subject: &str) -> bool {
    if subject == crate::run_record::COMMIT_MESSAGE || subject == crate::run_record::RESTORE_MESSAGE
    {
        return adlc_packs::changes::is_record_commit(top, folder, commit);
    }
    if subject == crate::planning::PLAN_FILES_SUBJECT {
        return is_run_folder_commit(top, folder, commit);
    }
    subject == crate::planning::RUN_FIELDS_SUBJECT && is_run_fields_commit(top, folder, commit)
}

/// Whether `commit` has one parent and changes only regular files inside the run's folder: it
/// adds, changes or deletes at least one, and nothing else.
fn is_run_folder_commit(top: &Path, folder: &str, commit: &str) -> bool {
    let Some(parents) = git(
        top,
        &[
            "rev-list",
            "--parents",
            "--max-count=1",
            "--end-of-options",
            commit,
        ],
    ) else {
        return false;
    };
    let [id, parent] = parents.trim().split(' ').collect::<Vec<_>>()[..] else {
        return false;
    };
    let Some(raw) = git(
        top,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
            parent,
            id,
        ],
    ) else {
        return false;
    };
    let fields: Vec<&str> = raw.split('\0').filter(|field| !field.is_empty()).collect();
    let prefix = format!(".adlc/changes/{folder}/");
    !fields.is_empty()
        && fields.len().is_multiple_of(2)
        && fields.chunks(2).all(|entry| {
            let header: Vec<&str> = entry[0].trim_start_matches(':').split(' ').collect();
            let regular = |mode: &str| matches!(mode, "100644" | "100755" | "000000");
            header.len() == 5
                && regular(header[0])
                && regular(header[1])
                && matches!(header[4], "A" | "M" | "D")
                && entry[1]
                    .strip_prefix(&prefix)
                    .is_some_and(|rest| !rest.is_empty())
        })
}

/// Whether `commit` has one parent and changes only the run's `ticket.json`, as a regular file.
fn is_run_fields_commit(top: &Path, folder: &str, commit: &str) -> bool {
    let Some(parents) = git(
        top,
        &[
            "rev-list",
            "--parents",
            "--max-count=1",
            "--end-of-options",
            commit,
        ],
    ) else {
        return false;
    };
    let [id, parent] = parents.trim().split(' ').collect::<Vec<_>>()[..] else {
        return false;
    };
    let Some(raw) = git(
        top,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--end-of-options",
            parent,
            id,
        ],
    ) else {
        return false;
    };
    let fields: Vec<&str> = raw.split('\0').filter(|field| !field.is_empty()).collect();
    let ticket = format!(".adlc/changes/{folder}/ticket.json");
    let [header, path] = fields[..] else {
        return false;
    };
    let header: Vec<&str> = header.trim_start_matches(':').split(' ').collect();
    path == ticket
        && header.len() == 5
        && header[0] == "100644"
        && header[1] == "100644"
        && header[4] == "M"
}

fn format_named(found: &[(String, String)]) -> String {
    let named = found
        .iter()
        .take(MAX_NAMED)
        .map(|(id, subject)| format!("{id} \"{subject}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let more = found.len().saturating_sub(MAX_NAMED);
    if more > 0 {
        format!("{named} and {more} more")
    } else {
        named
    }
}

/// Refuses a `done` while a commit of the run that has not left the machine breaks the
/// repository's `commit.subjectPattern` or, at a planning step (`plan`, `questions`,
/// `plan-approval`), changes only the run folder's plan files without a `chore(plan): …`
/// subject.
pub(crate) fn check(top: &Path, dir: &Path, st: &RunState, step: &str) -> Result<(), Refusal> {
    let pattern = pattern(top, dir)?;
    let check_plan_subjects = matches!(step, "plan" | "questions" | "plan-approval")
        && pattern
            .as_ref()
            .is_none_or(|pattern| pattern.is_match(PLAN_SUBJECT_EXAMPLE));
    if pattern.is_none() && !check_plan_subjects {
        return Ok(());
    }
    let commits = unsettled_commits(top, dir, st);
    if commits.is_empty() {
        return Ok(());
    }
    if let Some(pattern) = &pattern {
        let found: Vec<(String, String)> = commits
            .iter()
            .filter(|(_, _, subject)| !pattern.is_match(subject))
            .map(|(_, id, subject)| (id.clone(), subject.clone()))
            .collect();
        if !found.is_empty() {
            return Err(Refusal::new(
                REFUSAL,
                format!(
                    "These commit subjects do not match the repository's commit.subjectPattern `{}`: {}.",
                    pattern.as_str(),
                    format_named(&found),
                ),
                "Reword each subject to match the pattern, for example with `git commit --amend` for the last commit. Do not push. Then call done again.",
            ));
        }
    }
    if check_plan_subjects {
        let found: Vec<(String, String)> = commits
            .iter()
            .filter(|(full, _, subject)| {
                !valid_plan_subject(subject) && is_plan_files_commit(top, st.folder(), full)
            })
            .map(|(_, id, subject)| (id.clone(), subject.clone()))
            .collect();
        if !found.is_empty() {
            return Err(Refusal::new(
                REFUSAL,
                format!(
                    "These commits change only the run folder's plan files and must use a `chore(plan): …` subject: {}.",
                    format_named(&found),
                ),
                "Reword each plan commit subject to start with `chore(plan): `, for example with `git commit --amend -m \"chore(plan): update plan files\"` for the last commit. Do not push. Then call done again.",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn git(dir: &Path, args: &[&str]) -> String {
        crate::testutil::git(dir, args).unwrap().trim().to_owned()
    }

    /// Writes `files` (a `None` text deletes the file), then commits all changes. A commit
    /// without files is empty. `{folder}` in a path is the run's folder.
    fn commit(dir: &Path, subject: &str, files: &[(&str, Option<&str>)]) -> String {
        for (path, text) in files {
            let target = dir.join(path.replace("{folder}", "T-1"));
            match text {
                Some(text) => {
                    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
                    std::fs::write(target, text).unwrap();
                }
                None => std::fs::remove_file(target).unwrap(),
            }
        }
        git(dir, &["add", "--all"]);
        git(
            dir,
            &[
                "commit",
                "--quiet",
                "--allow-empty",
                "--no-gpg-sign",
                "-m",
                subject,
            ],
        );
        git(dir, &["rev-parse", "HEAD"])
    }

    /// A run whose base holds `config`, and the run's state.
    fn run(config: &str) -> (crate::testutil::Scratch, std::path::PathBuf, RunState) {
        let repo = crate::testutil::temp_repo("commit-subjects");
        std::fs::create_dir_all(repo.join(".adlc")).unwrap();
        std::fs::write(repo.join(".adlc/config.json"), config).unwrap();
        git(&repo, &["add", "--", ".adlc/config.json"]);
        commit(&repo, "base", &[]);
        let dir = repo.join(".git/run");
        std::fs::create_dir_all(&dir).unwrap();
        adlc_packs::changes::record_base(&repo, &dir).unwrap();
        std::fs::write(dir.join("state.json"), r#"{"branch":"main"}"#).unwrap();
        let st: RunState = serde_json::from_value(json!({
            "run": "T-1", "request": "Synthetic request", "session": "s-1", "open": 0,
            "status": "open", "flail": {}, "waiting_for": "agent", "questions": [],
            "answers": [],
        }))
        .unwrap();
        (repo, dir, st)
    }

    #[test]
    fn done_refuses_only_unpushed_run_commits_that_break_the_pattern() {
        let pattern = r#"{"commit":{"subjectPattern":"^(feat|fix)(\\(.+\\))?: "}}"#;
        let record = crate::run_record::COMMIT_MESSAGE;
        let restore = crate::run_record::RESTORE_MESSAGE;
        let fields = crate::planning::RUN_FIELDS_SUBJECT;
        let plan_files = crate::planning::PLAN_FILES_SUBJECT;
        let run_record = ".adlc/changes/{folder}/run-record.json";
        let (premortem, ticket, spec) = (
            ".adlc/changes/{folder}/premortem.json",
            ".adlc/changes/{folder}/ticket.json",
            ".adlc/changes/{folder}/spec.md",
        );
        type Files<'a> = &'a [(&'a str, Option<&'a str>)];
        // A row: the repository config, the commits after the base as subject and files,
        // whether the last commit was pushed, and the subjects that the refusal names. Every
        // other subject must stay out of the refusal.
        struct Row<'a> {
            name: &'a str,
            config: &'a str,
            commits: &'a [(&'a str, Files<'a>)],
            pushed: bool,
            refused: &'a [&'a str],
        }
        let rows = [
            Row {
                name: "all match",
                config: pattern,
                commits: &[("feat: one", &[]), ("fix(core): two", &[])],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "one breaks",
                config: pattern,
                commits: &[("feat: one", &[]), ("Update things", &[])],
                pushed: false,
                refused: &["Update things"],
            },
            Row {
                name: "pushed commits are settled",
                config: pattern,
                commits: &[("Update things", &[])],
                pushed: true,
                refused: &[],
            },
            Row {
                name: "no pattern",
                config: "{}",
                commits: &[("Update things", &[])],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "ADLC's record commit",
                config: pattern,
                commits: &[(record, &[(run_record, Some("{}"))])],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "ADLC's record commit folds a run file",
                config: pattern,
                commits: &[
                    ("feat: risk", &[(premortem, Some("{}"))]),
                    (record, &[(run_record, Some("{}")), (premortem, None)]),
                ],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "ADLC's restore commit",
                config: pattern,
                commits: &[
                    ("feat: record", &[(run_record, Some("{}"))]),
                    (restore, &[(run_record, Some("{\"a\":1}"))]),
                ],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "ADLC's run fields commit",
                config: pattern,
                commits: &[
                    ("feat: plan", &[(ticket, Some("{}"))]),
                    (fields, &[(ticket, Some("{\"a\":1}"))]),
                ],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "ADLC's plan files commit",
                config: pattern,
                commits: &[
                    ("feat: base", &[(premortem, Some("{}"))]),
                    (
                        plan_files,
                        &[
                            (ticket, Some("{}")),
                            (spec, Some("# Spec")),
                            (premortem, None),
                        ],
                    ),
                ],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "the plan files subject on a code change",
                config: pattern,
                commits: &[(
                    plan_files,
                    &[(spec, Some("# Spec")), ("src/lib.rs", Some("fn main() {}"))],
                )],
                pushed: false,
                refused: &[plan_files],
            },
            Row {
                name: "the plan files subject in another run folder",
                config: pattern,
                commits: &[(
                    plan_files,
                    &[(".adlc/changes/other/spec.md", Some("# Spec"))],
                )],
                pushed: false,
                refused: &[plan_files],
            },
            Row {
                name: "the plan files subject on an empty commit",
                config: pattern,
                commits: &[(plan_files, &[])],
                pushed: false,
                refused: &[plan_files],
            },
            Row {
                name: "ADLC's subject on a code change",
                config: pattern,
                commits: &[(
                    record,
                    &[
                        (run_record, Some("{}")),
                        ("src/lib.rs", Some("fn main() {}")),
                    ],
                )],
                pushed: false,
                refused: &[record],
            },
            Row {
                name: "ADLC's subject on an empty commit",
                config: pattern,
                commits: &[(record, &[])],
                pushed: false,
                refused: &[record],
            },
            Row {
                name: "ADLC's subject in another run folder",
                config: pattern,
                commits: &[(
                    record,
                    &[(".adlc/changes/other/run-record.json", Some("{}"))],
                )],
                pushed: false,
                refused: &[record],
            },
            Row {
                name: "the run fields subject on another file",
                config: pattern,
                commits: &[
                    ("feat: plan", &[(spec, Some("# Spec"))]),
                    (fields, &[(spec, Some("# Spec two"))]),
                ],
                pushed: false,
                refused: &[fields],
            },
            Row {
                name: "an agent commit under ADLC's commit still counts",
                config: pattern,
                commits: &[
                    ("Update things", &[("src/lib.rs", Some("fn main() {}"))]),
                    (record, &[(run_record, Some("{}"))]),
                ],
                pushed: false,
                refused: &["Update things"],
            },
            Row {
                name: "plan-only commit without chore(plan) is refused even with no pattern",
                config: "{}",
                commits: &[("feat(core): add work", &[(spec, Some("# Spec"))])],
                pushed: false,
                refused: &["feat(core): add work"],
            },
            Row {
                name: "plan-only commit with chore(plan) subject passes",
                config: "{}",
                commits: &[(
                    "chore(plan): update plan files",
                    &[
                        (spec, Some("# Spec")),
                        (ticket, Some("{}")),
                        (".adlc/changes/{folder}/questions.json", Some("[]")),
                    ],
                )],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "plan-only commit with blank summary after chore(plan): is refused",
                config: "{}",
                commits: &[("chore(plan):", &[(spec, Some("# Spec"))])],
                pushed: false,
                refused: &["chore(plan):"],
            },
            Row {
                name: "commit changing plan and code files keeps its feature subject",
                config: "{}",
                commits: &[(
                    "feat(core): add work",
                    &[(spec, Some("# Spec")), ("src/lib.rs", Some("fn main() {}"))],
                )],
                pushed: false,
                refused: &[],
            },
            Row {
                name: "pushed plan-only commit is settled",
                config: "{}",
                commits: &[("feat(core): add work", &[(spec, Some("# Spec"))])],
                pushed: true,
                refused: &[],
            },
            Row {
                name: "plan-only commit with repo pattern that accepts chore(plan) still requires chore(plan)",
                config: r#"{"commit":{"subjectPattern":"^(feat|fix|chore)(\\(.+\\))?: "}}"#,
                commits: &[("feat(core): add work", &[(spec, Some("# Spec"))])],
                pushed: false,
                refused: &["feat(core): add work"],
            },
        ];
        for row in rows {
            let name = row.name;
            let (repo, dir, mut st) = run(row.config);
            for (subject, files) in row.commits {
                commit(&repo, subject, files);
            }
            if row.pushed {
                st.branch_pushed = Some(git(&repo, &["rev-parse", "HEAD"]));
            }
            match check(&repo, &dir, &st, "plan") {
                Ok(()) => assert!(row.refused.is_empty(), "{name}: expected a refusal"),
                Err(refusal) => {
                    assert_eq!(refusal.code, REFUSAL, "{name}");
                    for (subject, _) in row.commits {
                        assert_eq!(
                            refusal.message.contains(&format!("\"{subject}\"")),
                            row.refused.contains(subject),
                            "{name}: {subject}: {}",
                            refusal.message
                        );
                    }
                }
            }
        }
        let write_review = |dir: &Path, pending: Option<Value>, reverted: Value| {
            let state = json!({
                "schema": "adlc.review/1",
                "round": 1,
                "phase": "passed",
                "from": "base",
                "to": "base",
                "documents_from": "base",
                "snapshot_commit": null,
                "reviewers": [],
                "may_write": [],
                "frozen": [],
                "results": [],
                "history": [],
                "verdicts": [],
                "follow_ups": [],
                "confirmed": [],
                "evidence": [],
                "owner_reason": null,
                "pending_revert": pending,
                "reverted": reverted,
            });
            std::fs::write(dir.join("review.json"), state.to_string()).unwrap();
        };
        let pending = |head: &str, snapshot: &str, paths: &[&str]| {
            json!({
                "head": head,
                "snapshot": snapshot,
                "paths": paths,
                "findings": [],
                "check": "test-command",
                "reviewed": snapshot,
                "step": "review",
            })
        };
        let revert_message = adlc_review::revert::MESSAGE;
        // A recorded revert commit id is exempt from the pattern.
        let (repo, dir, st) = run(pattern);
        let revert = commit(&repo, revert_message, &[("src/lib.rs", Some("reverted\n"))]);
        write_review(
            &dir,
            None,
            json!([{"check":"test-command","paths":["src/lib.rs"],"ids":["R1"],"commit":revert}]),
        );
        assert!(
            check(&repo, &dir, &st, "build").is_ok(),
            "the recorded revert commit id is exempt"
        );
        // The owner recovery commit is exempt only when it has the revert message and changes
        // exactly the recorded paths to the snapshot's content.
        let recovery_rows = [
            (
                "the owner recovery commit",
                vec!["src/a.rs"],
                "reviewed\n",
                &[][..],
                true,
            ),
            ("wrong content", vec!["src/a.rs"], "other\n", &[][..], false),
            (
                "an extra changed path",
                vec!["src/a.rs"],
                "reviewed\n",
                &[("src/other.rs", Some("extra\n"))][..],
                false,
            ),
            (
                "only some recorded paths",
                vec!["src/a.rs", "src/b.rs"],
                "reviewed\n",
                &[][..],
                false,
            ),
        ];
        for (name, paths, a_text, extra, exempt) in recovery_rows {
            let (repo, dir, st) = run(pattern);
            let files: Vec<(&str, Option<&str>)> = paths
                .iter()
                .map(|path| (*path, Some("reviewed\n")))
                .collect();
            let snapshot = commit(&repo, "feat: snapshot", &files);
            let head_files: Vec<(&str, Option<&str>)> =
                paths.iter().map(|path| (*path, Some("fixed\n"))).collect();
            let head = commit(&repo, "feat: head", &head_files);
            write_review(&dir, Some(pending(&head, &snapshot, &paths)), json!([]));
            let mut changed = vec![(paths[0], Some(a_text))];
            changed.extend_from_slice(extra);
            if name == "only some recorded paths" {
                // Restore only the first of the two recorded paths.
                changed = vec![("src/a.rs", Some("reviewed\n"))];
            }
            commit(&repo, revert_message, &changed);
            match check(&repo, &dir, &st, "build") {
                Ok(()) => assert!(exempt, "{name}: expected a refusal"),
                Err(refusal) => {
                    assert!(!exempt, "{name}: {refusal:?}");
                    assert!(
                        refusal.message.contains(revert_message),
                        "{name}: {refusal:?}"
                    );
                }
            }
        }
        // Another commit with the same subject after the owner's recovery commit is refused.
        let (repo, dir, st) = run(pattern);
        let snapshot = commit(&repo, "feat: snapshot", &[("src/a.rs", Some("reviewed\n"))]);
        let head = commit(&repo, "feat: head", &[("src/a.rs", Some("fixed\n"))]);
        write_review(
            &dir,
            Some(pending(&head, &snapshot, &["src/a.rs"])),
            json!([]),
        );
        commit(&repo, revert_message, &[("src/a.rs", Some("reviewed\n"))]);
        commit(&repo, revert_message, &[("src/a.rs", Some("fixed\n"))]);
        let refusal = check(&repo, &dir, &st, "build").unwrap_err();
        assert_eq!(refusal.code, REFUSAL, "{refusal:?}");
        assert!(refusal.message.contains(revert_message), "{refusal:?}");
        // Outside planning steps, no plan-subject check runs when no repo pattern is set, so
        // later steps keep their own protected-plan checks and add no extra git starts.
        let (repo, dir, st) = run("{}");
        commit(&repo, "feat(core): edit spec", &[(spec, Some("# Spec"))]);
        assert!(check(&repo, &dir, &st, "build").is_ok());
        assert_eq!(check(&repo, &dir, &st, "plan").unwrap_err().code, REFUSAL);
    }

    #[test]
    fn merge_commits_need_no_matching_subject() {
        let (repo, dir, st) = run(r#"{"commit":{"subjectPattern":"^feat: "}}"#);
        git(&repo, &["switch", "--quiet", "-c", "side"]);
        commit(&repo, "feat: side", &[]);
        git(&repo, &["switch", "--quiet", "-"]);
        commit(&repo, "feat: main", &[]);
        git(
            &repo,
            &[
                "merge",
                "--quiet",
                "--no-ff",
                "--no-gpg-sign",
                "-m",
                "Merge side",
                "side",
            ],
        );
        assert!(check(&repo, &dir, &st, "build").is_ok());
    }

    #[test]
    fn the_lines_name_the_pattern_then_the_owner_rule() {
        let (repo, dir, _) = run(r#"{"commit":{"subjectPattern":"^feat: "}}"#);
        let owner = Settings {
            commit_subject_rule: "{type}({scope}): {title-50} {emoji} {ticket-id}".into(),
            ..Settings::default()
        };
        let text = lines(&repo, &dir, &owner);
        let pattern = text.find("commit.subjectPattern").unwrap();
        let rule = text
            .find("Commit subject template: {type}({scope}): {title-50} {emoji} {ticket-id}")
            .unwrap();
        assert!(pattern < rule, "{text}");
        assert!(!text.contains("random emoji"), "{text}");
        assert!(
            text.contains(
                "{emoji} is one emoji that fits the change, picked once per run and reused in the title and every commit, never a negative or hostile emoji"
            ),
            "{text}"
        );
        let (repo, dir, _) = run("{}");
        assert!(lines(&repo, &dir, &Settings::default()).is_empty());
    }
}
