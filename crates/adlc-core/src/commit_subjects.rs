//! The commit subject rules of a run (contract §6, "`pull-request`: the title and commit
//! subjects"): the owner's `commit.subjectRule`, which the agent applies, and the repository's
//! `commit.subjectPattern`, which the core checks before a commit leaves the machine.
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
    if !settings.commit_subject_rule.is_empty() {
        text.push_str(&format!(
            "\nCommit subject rule: {}",
            settings.commit_subject_rule
        ));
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
/// match `pattern`, as short id and subject. Merge commits are left out.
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
        "--format=%h%x00%s",
        "HEAD",
        "--not",
        "--remotes=origin",
        base.as_str(),
    ];
    args.extend(settled.iter().map(String::as_str));
    git(top, &args)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .filter(|(_, subject)| !pattern.is_match(subject))
        .map(|(id, subject)| (id.to_owned(), subject.to_owned()))
        .collect()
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

    fn commit(dir: &Path, subject: &str) -> String {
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
        commit(&repo, "base");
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
        // A row: the subjects after the base, whether the last commit was pushed, and the
        // subjects that the refusal names.
        type Row<'a> = (&'a str, &'a str, &'a [&'a str], bool, &'a [&'a str]);
        let rows: &[Row] = &[
            (
                "all match",
                pattern,
                &["feat: one", "fix(core): two"],
                false,
                &[],
            ),
            (
                "one breaks",
                pattern,
                &["feat: one", "Update things"],
                false,
                &["Update things"],
            ),
            (
                "pushed commits are settled",
                pattern,
                &["Update things"],
                true,
                &[],
            ),
            ("no pattern", "{}", &["Update things"], false, &[]),
        ];
        for (name, config, subjects, pushed, refused) in rows {
            let (repo, dir, mut st) = run(config);
            for subject in *subjects {
                commit(&repo, subject);
            }
            if *pushed {
                st.branch_pushed = Some(git(&repo, &["rev-parse", "HEAD"]));
            }
            match check(&repo, &dir, &st) {
                Ok(()) => assert!(refused.is_empty(), "{name}: expected a refusal"),
                Err(refusal) => {
                    assert_eq!(refusal.code, REFUSAL, "{name}");
                    for subject in *refused {
                        assert!(
                            refusal.message.contains(subject),
                            "{name}: {}",
                            refusal.message
                        );
                    }
                    assert!(!refusal.message.contains("feat: one"), "{name}");
                }
            }
        }
    }

    #[test]
    fn merge_commits_need_no_matching_subject() {
        let (repo, dir, st) = run(r#"{"commit":{"subjectPattern":"^feat: "}}"#);
        git(&repo, &["switch", "--quiet", "-c", "side"]);
        commit(&repo, "feat: side");
        git(&repo, &["switch", "--quiet", "-"]);
        commit(&repo, "feat: main");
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
            commit_subject_rule: "Name the ticket".into(),
            ..Settings::default()
        };
        let text = lines(&repo, &dir, &owner);
        let pattern = text.find("commit.subjectPattern").unwrap();
        let rule = text.find("Commit subject rule: Name the ticket").unwrap();
        assert!(pattern < rule, "{text}");
        let (repo, dir, _) = run("{}");
        assert!(lines(&repo, &dir, &Settings::default()).is_empty());
    }
}
