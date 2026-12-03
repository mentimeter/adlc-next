//! The owner-confirmed change to frozen tests at build, shared by the core and the gate.
use crate::Error;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

/// The schema of the `refreeze` evidence on a later `test-first` statement.
pub const REFREEZE_SCHEMA: &str = "adlc.refreeze/1";
/// The longest reason the core records, the same limit as a confirmation reason.
pub const REFREEZE_REASON_LIMIT: usize = 2000;

/// Why and what the owner let the run change after `test-first` froze the tests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefreezeEvidence {
    pub schema: String,
    /// The owner's reason why the frozen test was wrong.
    pub reason: String,
    /// Subject commit of the `test-first` statement that froze the earlier tests.
    pub previous: String,
    /// Subject commit of the `test-first` statement that froze the tests again.
    pub head: String,
    /// The frozen tests that changed, sorted.
    pub files: Vec<String>,
    /// [`refreeze_digest`] of those files between `previous` and `head`.
    pub digest: String,
    /// Present only when the human gate policy accepted the change under a person's
    /// grant, after the model approver. Omitted otherwise, so an owner's re-freeze keeps
    /// its bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<RefreezePolicy>,
    /// `prompt` when the owner confirmed a stage of the re-freeze through the harness's
    /// native question prompt. Omitted for the page, so its bytes stay the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// The only [`RefreezeEvidence::source`] value: a stage came from the native prompt.
pub const REFREEZE_SOURCE_PROMPT: &str = "prompt";

/// What the human gate policy accepted in a re-freeze (contract §9.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefreezePolicy {
    /// The id of the run grant that opened `refreeze`.
    pub grant: String,
    /// [`refreeze_cut_diff`] of the frozen tests: the diff that the model approver read.
    pub diff: String,
}

/// The longest diff text that a re-freeze page or record shows, in characters.
pub const REFREEZE_DIFF_LIMIT: usize = 6000;
/// The line that ends a diff cut at [`REFREEZE_DIFF_LIMIT`].
pub const REFREEZE_DIFF_CUT: &str = "\n(The diff is cut here.)";

/// The diff of `files` from `before` to `after`, read with the trusted git, cut at
/// [`REFREEZE_DIFF_LIMIT`] characters with [`REFREEZE_DIFF_CUT`]. Empty when git fails.
pub fn refreeze_cut_diff(top: &Path, before: &str, after: &str, files: &[String]) -> String {
    let Ok(mut command) = crate::git_read_command(top) else {
        return String::new();
    };
    // Every option that shapes the text is fixed here, so the repository's own config
    // and attributes cannot change what the model approver reads or what the gate compares.
    command
        .args([
            "-c",
            "core.quotePath=true",
            "-c",
            "diff.suppressBlankEmpty=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--text",
            "--full-index",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--unified=3",
            "--inter-hunk-context=0",
            "--diff-algorithm=myers",
            "--no-indent-heuristic",
            "-O/dev/null",
            "--end-of-options",
            before,
            after,
            "--",
        ])
        .args(files);
    let diff = crate::git_output(&mut command, &[])
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default();
    let shown: String = diff.chars().take(REFREEZE_DIFF_LIMIT).collect();
    if shown.len() < diff.len() {
        format!("{shown}{REFREEZE_DIFF_CUT}")
    } else {
        shown
    }
}

impl RefreezeEvidence {
    /// Problems with the record itself, before history checks.
    pub fn shape_problem(&self) -> Option<&'static str> {
        let sorted = self.files.windows(2).all(|pair| pair[0] < pair[1]);
        if self.schema != REFREEZE_SCHEMA {
            Some("it has an unknown schema")
        } else if self.reason.trim().is_empty() || self.reason.len() > REFREEZE_REASON_LIMIT {
            Some("it has no reason, or the reason is too long")
        } else if self.files.is_empty() || !sorted {
            Some("it names no files, or the files are not sorted and unique")
        } else if self.previous == self.head {
            Some("it freezes the same commit again")
        } else if self
            .policy
            .as_ref()
            .is_some_and(|policy| !policy.grant.starts_with("grant-") || policy.diff.is_empty())
        {
            Some("it has a policy record without a grant or a diff")
        } else if self
            .source
            .as_deref()
            .is_some_and(|source| source != REFREEZE_SOURCE_PROMPT)
        {
            Some("it has an unknown source")
        } else {
            None
        }
    }
}

/// The digest of a change to frozen tests: each path with its blob id before and after.
/// Commit ids stay out of it, so a clean rebase keeps the digest.
pub fn refreeze_digest(blobs: &[(String, String, String)]) -> String {
    let mut sorted = blobs.to_vec();
    sorted.sort();
    let mut bytes = Vec::new();
    for (path, before, after) in sorted {
        for part in [path, before, after] {
            bytes.extend_from_slice(part.as_bytes());
            bytes.push(0);
        }
        bytes.push(b'\n');
    }
    crate::sha::digest(&bytes)
}

/// Regular-file blob ids of `paths` at `commit`, read with the trusted git. A path
/// that is missing or not a regular file is left out.
pub fn regular_blobs(
    top: &Path,
    commit: &str,
    paths: &[String],
) -> Result<BTreeMap<String, String>, Error> {
    if paths.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut command = crate::git_read_command(top)?;
    command
        .args(["ls-tree", "-z", "--end-of-options", commit, "--"])
        .args(paths);
    let output = crate::git_output(&mut command, &[]).map_err(|error| {
        Error::new(
            format!("Cannot read the frozen test objects: {error}."),
            "Fetch the run's commits, then retry.",
        )
    })?;
    if !output.status.success() {
        return Err(Error::new(
            format!(
                "Cannot read the frozen test objects at {commit}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            "Fetch the run's commits, then retry.",
        ));
    }
    let mut blobs = BTreeMap::new();
    for entry in output.stdout.split(|byte| *byte == 0) {
        let Ok(entry) = std::str::from_utf8(entry) else {
            continue;
        };
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split(' ');
        if let (Some(mode), Some("blob"), Some(oid)) = (parts.next(), parts.next(), parts.next())
            && matches!(mode, "100644" | "100755")
            && paths.iter().any(|wanted| wanted == path)
        {
            blobs.insert(path.to_owned(), oid.to_owned());
        }
    }
    Ok(blobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_ignores_order_and_binds_both_blobs() {
        let one = ("a".to_string(), "1".to_string(), "2".to_string());
        let two = ("b".to_string(), "3".to_string(), "4".to_string());
        assert_eq!(
            refreeze_digest(&[one.clone(), two.clone()]),
            refreeze_digest(&[two.clone(), one.clone()])
        );
        let changed = ("a".to_string(), "1".to_string(), "5".to_string());
        assert_ne!(refreeze_digest(&[one]), refreeze_digest(&[changed]));
        assert!(refreeze_digest(&[two]).starts_with("sha256:"));
    }

    #[test]
    fn shape_needs_a_reason_and_sorted_files() {
        let good = RefreezeEvidence {
            schema: REFREEZE_SCHEMA.into(),
            reason: "The fixture put its fake tool inside the checkout.".into(),
            previous: "a".into(),
            head: "b".into(),
            files: vec!["tests/a.rs".into(), "tests/b.rs".into()],
            digest: "sha256:0".into(),
            policy: None,
            source: None,
        };
        assert_eq!(good.shape_problem(), None);
        let prompt = RefreezeEvidence {
            source: Some(REFREEZE_SOURCE_PROMPT.into()),
            ..good.clone()
        };
        assert_eq!(prompt.shape_problem(), None);
        for bad in [
            RefreezeEvidence {
                reason: " ".into(),
                ..good.clone()
            },
            RefreezeEvidence {
                files: vec!["tests/b.rs".into(), "tests/a.rs".into()],
                ..good.clone()
            },
            RefreezeEvidence {
                files: vec![],
                ..good.clone()
            },
            RefreezeEvidence {
                head: "a".into(),
                ..good.clone()
            },
            RefreezeEvidence {
                schema: "adlc.refreeze/0".into(),
                ..good.clone()
            },
            RefreezeEvidence {
                source: Some("page".into()),
                ..good.clone()
            },
        ] {
            assert!(bad.shape_problem().is_some(), "{bad:?}");
        }
    }
}
