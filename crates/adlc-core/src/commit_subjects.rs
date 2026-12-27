//! The commit subject rules of a run (contract §6, "`pull-request`: the title and commit
//! subjects"): the owner's `commit.subjectRule`, which the agent applies, and the repository's
//! `commit.subjectPattern`, which ADLC checks before a commit leaves the machine. The
//! commits that ADLC wrote itself do not count, one by one.
use crate::{refusal::Refusal, settings::Settings, state::RunState};
use std::path::Path;

/// The refusal code when a commit of the run breaks the repository's pattern.
pub(crate) const REFUSAL: &str = "commit-subject";

/// The most commits that a refusal names.
const MAX_NAMED: usize = 10;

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

/// The commits from the run base to `HEAD` that are not settled and whose subject does not
/// match `pattern`, as short id and subject. Merge commits are left out, and so is each commit
/// that ADLC wrote itself ([`core_wrote`]). A commit under such a commit still counts.
pub(crate) fn violations(
    top: &Path,
    dir: &Path,
    st: &RunState,
    pattern: &regex::Regex,
) -> Vec<(String, String)> {
    let Ok(base) = adlc_packs::changes::base(dir) else {
        return Vec::new();
    };
    let settled = settled(top, dir, st);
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
        .filter(|(_, _, subject)| !pattern.is_match(subject))
        .filter(|(full, _, subject)| !core_wrote(top, st.folder(), full, subject))
        .map(|(_, id, subject)| (id.to_owned(), subject.to_owned()))
        .collect()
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

/// Refuses a `done` while a commit of the run that has not left the machine breaks the
/// repository's `commit.subjectPattern`.
pub(crate) fn check(top: &Path, dir: &Path, st: &RunState) -> Result<(), Refusal> {
    let Some(pattern) = pattern(top, dir)? else {
        return Ok(());
    };
    let found = violations(top, dir, st, &pattern);
    if found.is_empty() {
        return Ok(());
    }
    let named = found
        .iter()
        .take(MAX_NAMED)
        .map(|(id, subject)| format!("{id} \"{subject}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let more = found.len().saturating_sub(MAX_NAMED);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    Err(Refusal::new(
        REFUSAL,
        format!(
            "These commit subjects do not match the repository's commit.subjectPattern `{}`: {named}{more}.",
            pattern.as_str()
        ),
        "Reword each subject to match the pattern, for example with `git commit --amend` for the last commit. Do not push. Then call done again.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
            match check(&repo, &dir, &st) {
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
        assert!(check(&repo, &dir, &st).is_ok());
    }

    #[test]
    fn the_lines_name_the_pattern_then_the_owner_rule() {
        let (repo, dir, _) = run(r#"{"commit":{"subjectPattern":"^feat: "}}"#);
        let owner = Settings {
            commit_subject_rule: "{type}({scope}): {title-50} {ticket-id}".into(),
            ..Settings::default()
        };
        let text = lines(&repo, &dir, &owner);
        let pattern = text.find("commit.subjectPattern").unwrap();
        let rule = text
            .find("Commit subject template: {type}({scope}): {title-50} {ticket-id}")
            .unwrap();
        assert!(pattern < rule, "{text}");
        let (repo, dir, _) = run("{}");
        assert!(lines(&repo, &dir, &Settings::default()).is_empty());
    }
}
