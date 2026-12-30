//! Trusted, local-only reads. Never invoke a checkout's git wrapper or a network read.
use super::entry::{self, Facts};
use crate::{git::Repo, refusal::Refusal, restart, state::RunState};
use serde_json::{Value, json};
use std::{path::Path, process::Output};

pub const BASE_REF: &str = "refs/remotes/origin/HEAD";
pub fn output(top: &Path, args: &[&str]) -> Result<Output, Refusal> {
    let mut command = adlc_evidence::git_read_command(top)
        .map_err(|e| Refusal::new("trusted-git", e.message, e.next))?;
    adlc_evidence::git_output(command.args(args), &[]).map_err(error)
}
fn error(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        "retroactive-read",
        format!("Cannot read the committed work: {error}."),
        "Check the local git objects and fetch missing history, then retry.",
    )
}
pub fn read(top: &Path, args: &[&str]) -> Result<String, Refusal> {
    if let ["rev-parse", "--verify", name] = args
        && let Some(oid) = adlc_evidence::batched_rev(top, name)
    {
        return Ok(oid);
    }
    let out = output(top, args)?;
    if !out.status.success() {
        return Err(error(format!("git {} failed", args[0])));
    }
    String::from_utf8(out.stdout)
        .map(|s| s.trim_end_matches('\n').into())
        .map_err(error)
}
pub fn merge_bases(top: &Path, head: &str) -> Result<Vec<String>, Refusal> {
    let out = output(top, &["merge-base", "--all", BASE_REF, head])?;
    if !out.status.success() && out.status.code() != Some(1) {
        return Err(error("git merge-base failed"));
    }
    Ok(String::from_utf8(out.stdout)
        .map_err(error)?
        .lines()
        .map(str::to_string)
        .collect())
}
pub fn gather(repo: &Repo) -> Result<Value, Refusal> {
    if let Some(branch) = &repo.branch {
        let out = output(
            &repo.top,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ],
        )?;
        if out.status.code() == Some(1) {
            entry::decide(&Facts {
                unborn_head: true,
                ..Facts::default()
            })?;
        }
    }
    let origin_head = output(
        &repo.top,
        &["rev-parse", "--verify", &format!("{BASE_REF}^{{commit}}")],
    )?
    .status
    .success();
    let mut facts = Facts {
        origin_head,
        ..Facts::default()
    };
    if !origin_head {
        entry::decide(&facts)?;
    }
    let target = output(&repo.top, &["symbolic-ref", "--quiet", BASE_REF])?;
    if target.status.success() {
        let target = String::from_utf8(target.stdout).map_err(error)?;
        facts.default_branch = repo
            .branch
            .as_ref()
            .filter(|branch| target.trim_end() == format!("refs/remotes/origin/{branch}"))
            .cloned();
    }
    let head = read(&repo.top, &["rev-parse", "--verify", "HEAD"])?;
    let bases = merge_bases(&repo.top, &head)?;
    facts.merge_base_count = bases.len();
    if bases.len() != 1 {
        entry::decide(&facts)?;
    }
    let base = &bases[0];
    let range = format!("{base}..{head}");
    let commits = read(&repo.top, &["rev-list", "--reverse", &range])?;
    let commits: Vec<_> = commits.lines().collect();
    facts.commits_ahead = commits.len();
    if facts.default_branch.is_some()
        && let Some(newest) = commits.last()
    {
        let subject = read(&repo.top, &["show", "-s", "--format=%s", newest])?;
        let cleaned = super::intent::strip_prefix(&subject);
        let kind = super::intent::conventional_type(&subject);
        let rule = crate::settings::Settings::load()
            .map(|settings| settings.branch_name_rule)
            .unwrap_or_default();
        facts.branch_name =
            crate::settings::branch_name_suggestion(&rule, &repo.top, cleaned, kind.as_deref())
                .or_else(|| crate::worktree::worktree_name(cleaned))
                .filter(|name| {
                    facts.default_branch.as_deref() != Some(name.as_str())
                        && read(
                            &repo.top,
                            &[
                                "rev-parse",
                                "--verify",
                                "--quiet",
                                &format!("refs/heads/{name}"),
                            ],
                        )
                        .is_err()
                });
    }
    let digest = adlc_evidence::subject(
        &repo.top,
        &head,
        Some(adlc_evidence::Change {
            base,
            run: "retroactive",
        }),
    )
    .map_err(|e| error(e.message))?;
    facts.patch_id = digest.patch_id.is_some();
    facts.setup_only = facts.patch_id && super::setup::only(&repo.top, base, &head)?;
    let paths = read(
        &repo.top,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--name-only",
            "-z",
            base,
            &head,
            "--",
        ],
    )?;
    facts.other_ticket = paths
        .split('\0')
        .any(|p| p.starts_with(".adlc/changes/") && p.ends_with("/ticket.json"));
    if facts.other_ticket {
        facts.stopped_run = restart::carried_run(repo, base, &head)?;
        facts.stopped_folder = facts
            .stopped_run
            .as_deref()
            .map(|id| crate::state::folder_of(&repo.common_dir, id));
    }
    if let Err(mut refusal) = entry::decide(&facts) {
        if refusal.code == "retroactive-stopped-run"
            && let Some(id) = &facts.stopped_run
        {
            restart::add_certificate_notice(repo, id, &mut refusal.next);
        }
        return Err(refusal);
    }
    let mut recorded = Vec::new();
    for sha in commits.iter().take(50) {
        let subject = read(&repo.top, &["show", "-s", "--format=%s", sha])?;
        let subject = adlc_evidence::scrub(&subject, &[])
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect::<String>();
        recorded.push(json!({"sha":sha,"subject":subject}));
    }
    Ok(
        json!({"base":base,"baseRef":BASE_REF,"head":head,"tree":digest.git_tree,"patchId":digest.patch_id,"commitCount":commits.len(),"commits":recorded}),
    )
}

/// The commits that the run's checked statement chain certifies, oldest first. Empty until the
/// run has a certificate.
fn certified_commits(top: &Path, run: &str) -> Vec<String> {
    let Ok(entries) = adlc_evidence::checked_chain(top, run) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|(_, bytes)| {
            let statement: adlc_evidence::Statement = serde_json::from_slice(bytes).ok()?;
            if !["certificate", "minimal"].contains(&statement.predicate.step.as_str()) {
                return None;
            }
            let commit = statement
                .subject
                .first()
                .map(|subject| subject.digest.git_commit.clone())?;
            crate::pull_request_step::valid_commit(&commit).then_some(commit)
        })
        .collect()
}

fn is_ancestor(top: &Path, ancestor: &str, descendant: &str) -> Result<bool, Refusal> {
    Ok(
        output(top, &["merge-base", "--is-ancestor", ancestor, descendant])?
            .status
            .success(),
    )
}

/// Drops a leading conventional-commit prefix such as `feat(core): ` or `fix!: ` from a commit
/// subject so the suggested branch name leads with the issue or summary words.
pub fn check_moved(repo: &Repo, st: &RunState) -> Result<(), Refusal> {
    let Some(work) = &st.retroactive else {
        return Ok(());
    };
    let refused = |why| {
        Refusal::new(
            "retroactive-moved",
            format!("The branch moved since the run started: {why}."),
            crate::rebase::RETROACTIVE_RESTART_NEXT,
        )
    };
    let head = work["head"]
        .as_str()
        .ok_or_else(|| refused("the saved head is missing"))?;
    let base = work["base"]
        .as_str()
        .ok_or_else(|| refused("the saved base is missing"))?;
    let certified = certified_commits(&repo.top, &st.run);
    if let Some(certified_head) = certified.last() {
        // After certification the branch may carry an update merge or a conflict resolution
        // over a certified commit. The certified history must still hold the run's work and
        // base, and the latest certificate must remain in HEAD's history.
        if !is_ancestor(&repo.top, head, certified_head)? {
            return Err(refused(
                "the original head is no longer an ancestor of HEAD",
            ));
        }
        if !is_ancestor(&repo.top, certified_head, "HEAD")? {
            return Err(refused(
                "the certified commit is no longer an ancestor of HEAD",
            ));
        }
        let at_base = certified.iter().any(|commit| {
            is_ancestor(&repo.top, head, commit).unwrap_or(false)
                && is_ancestor(&repo.top, commit, certified_head).unwrap_or(false)
                && merge_bases(&repo.top, commit).is_ok_and(|bases| bases == [base])
        });
        if !at_base {
            return Err(refused("the merge-base changed"));
        }
    } else {
        if !is_ancestor(&repo.top, head, "HEAD")? {
            return Err(refused(
                "the original head is no longer an ancestor of HEAD",
            ));
        }
        if merge_bases(&repo.top, "HEAD").map_err(|_| refused("the merge-base cannot be read"))?
            != [base]
        {
            return Err(refused("the merge-base changed"));
        }
    }
    let dir = crate::state::run_dir(&repo.common_dir, &st.run);
    let steps = crate::signals::load(&dir)?;
    let approved = steps.is_some_and(|signals| {
        signals
            .derived
            .steps
            .iter()
            .take(st.open)
            .any(|s| s == "plan-approval")
    });
    if !approved {
        // Inspect every intermediate commit: a code change followed by a revert is not a plan-only history.
        let paths = read(
            &repo.top,
            &[
                "log",
                "--format=",
                "--name-only",
                "--no-renames",
                "-z",
                &format!("{head}..HEAD"),
                "--",
            ],
        )?;
        let merged_paths = read(
            &repo.top,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                head,
                "HEAD",
                "--",
            ],
        )?;
        let prefix = format!(".adlc/changes/{}/", st.folder());
        let config_allowed = paths
            .split('\0')
            .chain(merged_paths.split('\0'))
            .any(|part| part == crate::test_command::CONFIG)
            && crate::test_command::planning_config_history(repo, st, head);
        if paths
            .split('\0')
            .chain(merged_paths.split('\0'))
            .filter(|p| !p.is_empty())
            .any(|p| {
                if p == crate::test_command::CONFIG {
                    return !config_allowed;
                }
                !p.starts_with(&prefix)
                    || !["ticket.json", "spec.md", "questions.json", "practices.json"]
                        .contains(&p.strip_prefix(&prefix).unwrap_or(""))
            })
        {
            return Err(refused(
                "commits before plan approval changed files other than this run's plan",
            ));
        }
    }
    Ok(())
}
