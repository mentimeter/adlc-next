//! Checked-step statements. The engine must record evidence before advancing.
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
    steps::StepTable,
};
use adlc_evidence::{
    PREDICATE_TYPE, Predicate, STATEMENT_TYPE, Statement, StepResult, Subject, Tool,
};
use std::path::Path;
use std::{io::Write, process::Stdio};

pub(crate) fn checked(step: &str) -> bool {
    matches!(
        step,
        "test-first" | "build" | "static-checks" | "mutation" | "review" | "second-opinion"
    )
}

fn failure(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

fn git(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    git_with_input(top, args, None)
}

fn git_with_input(top: &Path, args: &[&str], input: Option<&[u8]>) -> Result<String, Refusal> {
    let mut command = adlc_evidence::git_read_command(top).map_err(failure)?;
    command.env("GIT_NO_REPLACE_OBJECTS", "1").args(args);
    let output = (|| -> std::io::Result<_> {
        let Some(input) = input else {
            return command.output();
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let write = child.stdin.take().expect("piped stdin").write_all(input);
        let output = child.wait_with_output();
        write?;
        output
    })()
    .map_err(|error| {
        Refusal::new(
            "evidence",
            format!("Cannot run git: {error}."),
            "Install git and put it on PATH, then retry done.",
        )
    })?;
    if !output.status.success() {
        return Err(Refusal::new(
            "evidence",
            String::from_utf8_lossy(&output.stderr).trim(),
            "Fix the git error, then retry done.",
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim_end().into())
}

/// Checked and closing statements must describe the committed working tree.
pub fn require_clean(repo: &Repo, step: &str) -> Result<(), Refusal> {
    let index = git(&repo.top, &["ls-files", "-v", "-z"])?;
    let flagged: Vec<_> = index
        .split('\0')
        .filter(|entry| {
            entry
                .as_bytes()
                .first()
                .is_some_and(|tag| *tag == b'S' || tag.is_ascii_lowercase())
        })
        .map(|entry| &entry[2..])
        .collect();
    let mut hidden = Vec::new();
    if !flagged.is_empty() {
        let staged = git(&repo.top, &["ls-files", "-s", "-z"])?;
        let blobs: std::collections::BTreeMap<_, _> = staged
            .split('\0')
            .filter_map(|entry| {
                let (metadata, path) = entry.split_once('\t')?;
                let mut fields = metadata.split_whitespace();
                Some((path, (fields.next()?, fields.next()?)))
            })
            .collect();
        for path in flagged {
            let metadata = match std::fs::symlink_metadata(repo.top.join(path)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(Refusal::new(
                        "uncommitted-changes",
                        format!("Cannot read flagged path {path}: {error}."),
                        "Make the path readable, then retry done.",
                    ));
                }
                Ok(metadata) => metadata,
            };
            let Some(&(mode, expected)) = blobs.get(path) else {
                hidden.push(path);
                continue;
            };
            // Gitlinks are directories, not blobs. Status below inspects them
            // with ignore settings disabled; other directory replacements differ.
            if mode == "160000" && metadata.is_dir() {
                continue;
            }
            let actual = if metadata.is_symlink() {
                let target = std::fs::read_link(repo.top.join(path)).map_err(|error| {
                    Refusal::new(
                        "uncommitted-changes",
                        format!("Cannot read flagged link {path}: {error}."),
                        "Make the link readable, then retry done.",
                    )
                })?;
                // Hash the link text, not the contents of the file it points to.
                git_with_input(
                    &repo.top,
                    &["hash-object", "--stdin"],
                    Some(target.as_os_str().as_encoded_bytes()),
                )?
            } else if metadata.is_file() {
                git(&repo.top, &["hash-object", "--", path])?
            } else {
                hidden.push(path);
                continue;
            };
            if actual != expected {
                hidden.push(path);
            }
        }
    }
    if !hidden.is_empty() {
        return Err(Refusal::new(
            "uncommitted-changes",
            format!(
                "Cannot record {step} while index flags hide tracked paths: {}.",
                list_paths(&hidden)
            ),
            "Run git update-index --no-skip-worktree / --no-assume-unchanged on them, commit or remove the changes, then retry done.",
        ));
    }
    let status = git(
        &repo.top,
        &[
            "status",
            "--porcelain",
            "--untracked-files=no",
            "--ignore-submodules=none",
        ],
    )?;
    let untracked = adlc_evidence::untracked(&repo.top).map_err(failure)?;
    let paths: Vec<_> = status
        .lines()
        .map(|line| &line[3..])
        .chain(untracked.iter().map(String::as_str))
        .collect();
    if paths.is_empty() {
        return Ok(());
    }
    Err(Refusal::new(
        "uncommitted-changes",
        format!(
            "Cannot record {step} with uncommitted changes: {}.",
            list_paths(&paths)
        ),
        "Commit or remove these changes, then retry done.",
    ))
}

fn list_paths(paths: &[&str]) -> String {
    let mut listed = paths.iter().take(5).copied().collect::<Vec<_>>().join(", ");
    if paths.len() > 5 {
        listed.push_str(&format!(" +{} more", paths.len() - 5));
    }
    listed
}

pub(crate) fn head(repo: &Repo) -> Result<String, Refusal> {
    git(&repo.top, &["rev-parse", "--verify", "HEAD^{commit}"])
}

#[derive(Default)]
pub struct Recorded {
    pub notice: Option<String>,
    /// The reviewers passed, but that pass is not yet bound to a clean HEAD.
    pub review_pending: bool,
}

/// Record the checked commit before advancing. A retry reuses the local statement
/// after a failed push only while its subject and result are unchanged.
pub fn record(
    repo: &Repo,
    st: &RunState,
    step: &str,
    table: &StepTable,
) -> Result<Recorded, Refusal> {
    if !checked(step) {
        return Ok(Recorded::default());
    }
    require_clean(repo, step)?;
    if closed(repo, st)? {
        return Ok(Recorded::default());
    }
    let reference = st.branch.as_ref().map_or_else(
        || "HEAD^{commit}".into(),
        |branch| format!("refs/heads/{branch}^{{commit}}"),
    );
    let head = git(&repo.top, &["rev-parse", "--verify", &reference]).map_err(|error| {
        Refusal::new(
            "evidence",
            error.message,
            "Make the first commit, then retry done.",
        )
    })?;
    if git(&repo.top, &["rev-parse", "--verify", "HEAD^{commit}"])? != head {
        return Err(Refusal::new(
            "evidence",
            "HEAD differs from the run's branch commit.",
            format!(
                "Check out {}, then retry done.",
                st.branch.as_deref().unwrap_or("HEAD")
            ),
        ));
    }
    let origin = git(&repo.top, &["remote"])?
        .lines()
        .any(|remote| remote == "origin");
    let base = git(
        &repo.top,
        &["rev-parse", "--verify", "refs/remotes/origin/HEAD^{commit}"],
    )
    .ok()
    .filter(|base| git(&repo.top, &["merge-base", base, &head]).is_ok());
    if origin && base.is_none() {
        return Err(Refusal::new(
            "evidence",
            "The origin default branch has no usable base commit.",
            "Run `git remote set-head origin --auto`, then retry done.",
        ));
    }
    let digest = adlc_evidence::subject(&repo.top, &head, base.as_deref()).map_err(failure)?;
    let review = if step == "review" {
        Some(
            adlc_review::step::terminal(&state::run_dir(&repo.common_dir, &st.run))
                .map_err(|message| {
                    Refusal::new("evidence", message, "Restore review.json and retry done.")
                })?
                .ok_or_else(|| {
                    Refusal::new(
                        "evidence",
                        "Review has no terminal result to record.",
                        "Finish the review before calling done.",
                    )
                })?,
        )
    } else {
        None
    };
    let mut result = review
        .as_ref()
        .map_or(StepResult::Pass, |review| review.result.clone());
    let reviewed_pass = review.is_some() && result == StepResult::Pass;
    let mut notices = Vec::new();
    if let Some(review) = &review {
        let worktree = adlc_review::snapshot::tree(&repo.top).map_err(|message| {
            Refusal::new(
                "evidence",
                message,
                "Restore the reviewed tree and retry done.",
            )
        })?;
        if review.reviewed_tree != digest.git_tree || review.reviewed_tree != worktree {
            if result == StepResult::Pass {
                result = StepResult::NeedsAttention;
            }
            notices.push("HEAD or the worktree differs from the reviewed snapshot tree. No passing review was recorded.".into());
        }
        if reviewed_pass && result != StepResult::Pass {
            if review.reviewed_tree != worktree {
                notices.push("Restore the reviewed tree, commit the restored changes, then call done; otherwise ask the owner to stop this run and start a new one.".into());
            } else {
                notices.push("Commit the reviewed changes (including review-verdicts.json and the fix), then call done.".into());
            }
        } else if review.result != StepResult::Pass
            && (review.reviewed_tree != digest.git_tree || review.reviewed_tree != worktree)
        {
            notices.push("Call next to see the run's current review questions and status.".into());
        }
        if let Some(reason) = &review.notice {
            notices.push(reason.clone());
        }
    }
    let review_pending = reviewed_pass && result != StepResult::Pass;
    let notice = (!notices.is_empty()).then(|| notices.join(" "));
    let (reviewers, evidence, missing_capabilities) = review.map_or_else(
        || (vec![], vec![], vec![]),
        |review| {
            (
                review.reviewers,
                review.evidence,
                review.missing_capabilities,
            )
        },
    );
    let entries = adlc_evidence::read_chain(&repo.top, &st.run).map_err(failure)?;
    if let Some((_, bytes)) = entries.last() {
        let last: Statement = serde_json::from_slice(bytes).map_err(|error| {
            Refusal::new(
                "evidence",
                format!("Cannot read the last statement: {error}."),
                "Restore the certificate ref, then retry done.",
            )
        })?;
        if last.predicate.step == step
            && last.predicate.result == result
            && last.predicate.reviewers == reviewers
            && last.predicate.evidence == evidence
            && last.predicate.missing_capabilities == missing_capabilities
            && last
                .subject
                .iter()
                .any(|s| s.name == "change" && s.digest == digest)
        {
            adlc_evidence::check_chain(&repo.top, &st.run, &adlc_evidence::Verify::Unsigned)
                .map_err(failure)?;
            return Ok(Recorded {
                notice,
                review_pending,
            });
        }
    }
    let statement = Statement {
        _type: STATEMENT_TYPE.into(),
        subject: vec![Subject {
            name: "change".into(),
            digest,
        }],
        predicate_type: PREDICATE_TYPE.into(),
        predicate: Predicate {
            ticket: st.run.clone(),
            step: step.into(),
            result,
            signals: crate::signals::signal_ids(&state::run_dir(&repo.common_dir, &st.run), table)?,
            reviewers,
            missing_capabilities,
            evidence,
            tool: Tool {
                version: crate::version().into(),
                policy: None,
            },
            previous: None,
            time: adlc_evidence::timestamp(),
        },
    };
    adlc_evidence::append_local(
        &repo.top,
        &st.run,
        statement,
        &crate::signing::load_for_approval(&repo.top)?.signer,
    )
    .map_err(failure)?;
    Ok(Recorded {
        notice,
        review_pending,
    })
}

/// A local certificate lets a retry skip recording the step again and reach
/// close_run's existing-certificate path to publish the refs.
pub fn closed(repo: &Repo, st: &RunState) -> Result<bool, Refusal> {
    adlc_evidence::check_chain(&repo.top, &st.run, &adlc_evidence::Verify::Unsigned)
        .map_err(failure)?;
    let entries = adlc_evidence::read_chain(&repo.top, &st.run).map_err(failure)?;
    let Some((_, bytes)) = entries.last() else {
        return Ok(false);
    };
    let last: Statement = serde_json::from_slice(bytes).map_err(|error| {
        Refusal::new(
            "evidence",
            format!("Cannot read the last statement: {error}."),
            "Restore the certificate ref, then retry done.",
        )
    })?;
    let reference = st.branch.as_ref().map_or_else(
        || "HEAD^{commit}".into(),
        |branch| format!("refs/heads/{branch}^{{commit}}"),
    );
    let head = git(&repo.top, &["rev-parse", "--verify", &reference])?;
    Ok(
        matches!(last.predicate.step.as_str(), "certificate" | "minimal")
            && last
                .subject
                .iter()
                .any(|s| s.name == "change" && s.digest.git_commit == head),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn clone_local_ignores_do_not_hide_untracked() {
        let mut missed = vec![];
        for source in [
            "info",
            "config",
            "untracked",
            "upper",
            "ignore-case",
            "committed",
        ] {
            let repo = flagged_repo("clean-local-ignore");
            match source {
                "info" => {
                    std::fs::write(repo.top.join(".git/info/exclude"), "hidden.rs\n").unwrap()
                }
                "config" => {
                    std::fs::write(repo.top.join(".git/local-ignore"), "hidden.rs\n").unwrap();
                    super::git(
                        &repo.top,
                        &["config", "core.excludesFile", ".git/local-ignore"],
                    )
                    .unwrap();
                }
                "untracked" => std::fs::write(repo.top.join(".gitignore"), "*\n").unwrap(),
                // A case-insensitive filesystem loads this as .gitignore and
                // proves that the self-ignoring uppercase file cannot hide.
                "upper" => std::fs::write(repo.top.join(".GITIGNORE"), "*\n").unwrap(),
                "ignore-case" => {
                    // A case-sensitive filesystem can store both names and
                    // proves that clone-local core.ignoreCase cannot hide A.rs.
                    std::fs::write(repo.top.join("a.rs"), "synthetic\n").unwrap();
                    super::git(&repo.top, &["add", "a.rs"]).unwrap();
                    super::git(
                        &repo.top,
                        &[
                            "commit",
                            "--quiet",
                            "--no-gpg-sign",
                            "-m",
                            "Track lowercase path",
                        ],
                    )
                    .unwrap();
                    super::git(&repo.top, &["config", "core.ignoreCase", "true"]).unwrap();
                    std::fs::write(repo.top.join("A.rs"), "synthetic\n").unwrap();
                    let entries = std::fs::read_dir(&repo.top)
                        .unwrap()
                        .filter(|entry| {
                            entry
                                .as_ref()
                                .unwrap()
                                .file_name()
                                .to_string_lossy()
                                .eq_ignore_ascii_case("a.rs")
                        })
                        .count();
                    if entries == 1 {
                        eprintln!("skipped: ignore-case requires a case-sensitive filesystem");
                        continue;
                    }
                }
                _ => {
                    std::fs::write(repo.top.join(".gitignore"), "hidden.rs\n").unwrap();
                    super::git(&repo.top, &["add", ".gitignore"]).unwrap();
                    super::git(
                        &repo.top,
                        &[
                            "commit",
                            "--quiet",
                            "--no-gpg-sign",
                            "-m",
                            "Ignore generated file",
                        ],
                    )
                    .unwrap();
                }
            }
            if source != "ignore-case" {
                std::fs::write(repo.top.join("hidden.rs"), "synthetic\n").unwrap();
            }
            let result = super::require_clean(&repo, "build");
            if source == "committed" {
                result.unwrap();
            } else if let Err(refusal) = result {
                assert_eq!(refusal.code, "uncommitted-changes");
                assert!(refusal.message.contains(match source {
                    "untracked" => ".gitignore",
                    "upper" => ".GITIGNORE",
                    "ignore-case" => "A.rs",
                    _ => "hidden.rs",
                }));
                assert_eq!(
                    refusal.next,
                    "Commit or remove these changes, then retry done."
                );
            } else {
                missed.push(source);
            }
        }
        assert!(
            missed.is_empty(),
            "ignored untracked changes escaped: {missed:?}"
        );
    }

    fn flagged_repo(label: &str) -> crate::git::Repo {
        let top = crate::testutil::temp_repo(label);
        std::fs::write(top.join("base.txt"), "base\n").unwrap();
        super::git(&top, &["add", "base.txt"]).unwrap();
        super::git(
            &top,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic base"],
        )
        .unwrap();
        crate::git::discover(&top).unwrap()
    }

    #[test]
    fn clean_or_sparse_index_flags_pass_the_clean_tree_check() {
        let repo = flagged_repo("clean-sparse-flags");
        for flag in ["--skip-worktree", "--assume-unchanged"] {
            super::git(&repo.top, &["update-index", flag, "base.txt"]).unwrap();
            super::require_clean(&repo, "build").unwrap();
            super::git(
                &repo.top,
                &[
                    "update-index",
                    "--no-skip-worktree",
                    "--no-assume-unchanged",
                    "base.txt",
                ],
            )
            .unwrap();
        }
        super::git(&repo.top, &["update-index", "--skip-worktree", "base.txt"]).unwrap();
        std::fs::remove_file(repo.top.join("base.txt")).unwrap();
        super::require_clean(&repo, "build").unwrap();
        std::fs::write(repo.top.join("base.txt"), "Changed sparse entry\n").unwrap();
        let refusal = super::require_clean(&repo, "build").unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains("base.txt"));
    }

    #[test]
    fn ignore_stat_accepts_matching_content_but_refuses_an_edit() {
        let repo = flagged_repo("clean-ignore-stat");
        super::git(&repo.top, &["config", "core.ignoreStat", "true"]).unwrap();
        super::git(&repo.top, &["update-index", "--really-refresh"]).unwrap();
        assert!(
            super::git(&repo.top, &["ls-files", "-v"])
                .unwrap()
                .starts_with("h ")
        );
        super::require_clean(&repo, "build").unwrap();
        std::fs::write(repo.top.join("base.txt"), "Hidden modified content\n").unwrap();
        let refusal = super::require_clean(&repo, "build").unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains("base.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn flagged_links_compare_link_text_and_directories_do_not_hide_edits() {
        let repo = flagged_repo("flagged-link-content");
        std::os::unix::fs::symlink("base.txt", repo.top.join("link")).unwrap();
        super::git(&repo.top, &["add", "link"]).unwrap();
        super::git(
            &repo.top,
            &["commit", "--quiet", "--no-gpg-sign", "-m", "Synthetic link"],
        )
        .unwrap();
        super::git(&repo.top, &["update-index", "--skip-worktree", "link"]).unwrap();
        super::require_clean(&repo, "build").unwrap();
        std::fs::remove_file(repo.top.join("link")).unwrap();
        std::os::unix::fs::symlink("missing", repo.top.join("link")).unwrap();
        let refusal = super::require_clean(&repo, "build").unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains("link"));
        std::fs::remove_file(repo.top.join("link")).unwrap();
        std::fs::create_dir(repo.top.join("link")).unwrap();
        let refusal = super::require_clean(&repo, "build").unwrap_err();
        assert_eq!(refusal.code, "uncommitted-changes");
        assert!(refusal.message.contains("link"));
    }

    #[test]
    fn only_checked_steps_get_run_statements() {
        for step in [
            "test-first",
            "build",
            "static-checks",
            "mutation",
            "review",
            "second-opinion",
        ] {
            assert!(super::checked(step), "{step}");
        }
        for step in [
            "plan",
            "questions",
            "plan-approval",
            "certificate",
            "minimal",
            "custom",
        ] {
            assert!(!super::checked(step), "{step}");
        }
    }
}
