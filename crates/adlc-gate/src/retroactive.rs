//! Retroactive claims are checked against objects, never by running PR code.
use crate::{
    checks::matching_subject,
    git,
    report::{ExistingCommit, Retroactive, name},
};
use adlc_evidence::{Change, Digest, Error, Secret, Statement};
use serde_json::Value;
use std::path::Path;

/// When `head` is one or more clean update merges of `default_tip` over an earlier branch commit,
/// returns that pre-merge commit (contract §9.1, "Update merges").
fn pre_update_merge(top: &Path, head: &str, default_tip: &str) -> Option<String> {
    let mut current = head.to_owned();
    let mut stepped = false;
    for _ in 0..8 {
        let line = git::text(top, &["rev-list", "--parents", "-n", "1", &current]).ok()?;
        let ids: Vec<&str> = line.split_whitespace().collect();
        let [_, first, second] = ids.as_slice() else {
            break;
        };
        if !git::is_ancestor(top, second, default_tip).ok()? {
            break;
        }
        current = (*first).to_owned();
        stepped = true;
    }
    if !stepped {
        return None;
    }
    adlc_evidence::is_update_merge(top, head, &current, default_tip)
        .ok()
        .filter(|&ok| ok)
        .map(|_| current)
}

/// Whether every merge after `certified` up to `head` is an update merge or a conflict
/// resolution of `certified` against `default_tip`.
fn post_certificate_movement(top: &Path, certified: &str, head: &str, default_tip: &str) -> bool {
    let Ok(merges) = git::text(
        top,
        &[
            "rev-list",
            "--merges",
            &format!("{certified}..{head}"),
            "--",
        ],
    ) else {
        return false;
    };
    let merges: Vec<&str> = merges
        .lines()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .collect();
    !merges.is_empty()
        && merges.iter().all(|merge| {
            adlc_evidence::is_update_merge(top, merge, certified, default_tip).unwrap_or(false)
                || adlc_evidence::resolution::find(top, certified, merge, default_tip)
                    .ok()
                    .flatten()
                    .is_some_and(|found| {
                        found.commit == *merge
                            && found.tier != adlc_evidence::resolution::Tier::Outside
                    })
        })
}

/// Whether `head` moved past the recorded base only after a certificate that still holds the
/// recorded head and base: through update merges or conflict resolutions over that certificate.
fn certified_movement_from_base(
    top: &Path,
    head: &str,
    default_tip: &str,
    base: &str,
    original: &str,
    statements: &[Statement],
) -> bool {
    statements
        .iter()
        .filter(|statement| matches!(statement.predicate.step.as_str(), "certificate" | "minimal"))
        .filter_map(|statement| {
            statement
                .subject
                .first()
                .map(|subject| subject.digest.git_commit.as_str())
        })
        .any(|certified| {
            git::is_ancestor(top, original, certified).unwrap_or(false)
                && git::is_ancestor(top, certified, head).unwrap_or(false)
                && git::merge_base(top, default_tip, certified).ok().as_deref() == Some(base)
                && post_certificate_movement(top, certified, head, default_tip)
        })
}

pub(crate) fn check(
    view: &git::View,
    id: &str,
    ticket: &Value,
    statements: &[Statement],
    findings: &mut Vec<String>,
    redactor: &Secret,
) -> Result<Option<Retroactive>, Error> {
    let Some(work) = ticket.get("retroactive") else {
        findings.push("Missing retroactive record for base-proof; restore the approved ticket and restart the run.".into());
        return Ok(None);
    };
    // ticket::find has already validated object ids and the record's shape.
    let base = work["base"].as_str().unwrap();
    let recorded = work["head"].as_str().unwrap();
    let patch = work["patchId"].as_str().unwrap();
    let top = &view.path;
    let merge = git::merge_base(top, &view.base, &view.head)?;
    let original = git::resolve(top, recorded).ok();
    if let Some(original) = &original {
        let Ok(trusted) = git::merge_base(top, &view.base, original) else {
            findings.push("The retroactive run's recorded head is outside this pull request's history; restart the run for this pull request.".into());
            return Ok(None);
        };
        if base != trusted {
            findings.push("The retroactive run's base differs from the gate's merge-base; restart the run from the trusted base.".into());
        }
        let actual = adlc_evidence::subject(top, original, Some(Change { base, run: id }))?;
        if actual.patch_id.as_deref() != Some(patch) {
            findings.push("The retroactive run's recorded head has a different patch id; restart the run for this change.".into());
        }
        let update_merge_from_base = pre_update_merge(top, &view.head, &view.base)
            .and_then(|pre| git::merge_base(top, &view.base, &pre).ok())
            .is_some_and(|pre_base| pre_base == base)
            || certified_movement_from_base(
                top, &view.head, &view.base, base, original, statements,
            );
        if git::is_ancestor(top, original, &view.head)? && base != merge && !update_merge_from_base
        {
            findings.push("The retroactive run's base differs from the gate's merge-base; restart the run from the trusted base.".into());
        }
    } else if git::resolve(top, base).is_err() || !git::is_ancestor(top, base, &merge)? {
        findings.push("The retroactive run's base is missing or outside the gate's base history; fetch the base history and restart the run from the trusted base.".into());
    }
    // A clean rebase may remove both original objects. The approved record pins
    // the patch id, just as a signed statement does for matching_subject.
    let tree = original
        .as_deref()
        .map(|sha| git::text(top, &["rev-parse", &format!("{sha}^{{tree}}")]))
        .transpose()?
        .unwrap_or_else(|| "0".repeat(40));
    let digest = Digest {
        git_commit: recorded.into(),
        git_tree: tree,
        patch_id: Some(patch.into()),
    };
    let Some(head) = matching_subject(
        top,
        Change {
            base: &view.base,
            run: id,
        },
        &view.head,
        &digest,
        false,
        None,
    )?
    else {
        findings.push("The retroactive run's recorded head is outside this pull request's history; restart the run for this pull request.".into());
        return Ok(None);
    };
    let history = git::text(
        top,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            &head,
            &format!("^{merge}"),
        ],
    )?;
    let commits = history
        .lines()
        .take(20)
        .map(|sha| {
            let subject = git::text(top, &["show", "-s", "--format=%s", sha])?;
            Ok(ExistingCommit {
                sha: sha.into(),
                subject: name(&redactor.scrub(&subject)),
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let head_base = git::merge_base(top, &view.base, &head)?;
    Ok(Some(Retroactive {
        base: head_base,
        head,
        commit_count: history.lines().count(),
        commits,
        owner: owner(work, redactor),
        intent: match work["intent"]["source"].as_str().unwrap_or_default() {
            "request" => "the request",
            "pull-request" => "the pull request description",
            "commits" => "the commit messages",
            _ => "the owner's answer",
        }
        .into(),
    }))
}

// Display only. No requirement or verdict depends on owner.kind.
fn owner(work: &Value, redactor: &Secret) -> String {
    let owner = &work["owner"];
    if owner["kind"] == "pr-approvers" {
        let mut logins: Vec<_> = owner["approvers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["login"].as_str())
            .filter(|login| valid_login(login))
            .map(|login| name(&redactor.scrub(login)))
            .collect();
        logins.sort();
        logins.dedup();
        return format!(
            "Owner: approved on GitHub by {} at {}, pull request #{} (recorded by the run, not checked).",
            logins.join(", "),
            &work["head"].as_str().unwrap()[..12],
            owner["pullRequest"]["number"]
        );
    }
    let reason = match owner["reason"].as_str().unwrap_or_default() {
        "no-token" => "no GitHub token was available",
        "no-github-origin" => "origin was not a GitHub repository",
        "head-not-pushed" => "the head was not pushed to GitHub",
        "no-open-pull-request" => "no open pull request when the run started",
        "several-pull-requests" => "several pull requests matched the branch",
        "too-many-reviews" => "the pull request had too many reviews to read",
        "no-approval-of-head" => "no person approved this head on GitHub",
        _ => "GitHub could not be read",
    };
    format!("Owner: the person who ran it ({reason}).")
}

fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 39
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
