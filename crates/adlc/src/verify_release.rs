//! The adlc-next release that the pull request verify workflow installs.
//!
//! The workflow downloads the Linux archive and `SHA256SUMS` from a published release with the
//! consumer repository's own token. So `init --verify-ci` pins only a release that has both files,
//! and doctor warns when the pinned release does not have them.
use crate::refusal::Refusal;
use std::path::Path;

/// The repository that publishes adlc-next releases.
pub const RELEASE_REPOSITORY: &str = "mentimeter/adlc-next";

/// The checksum file of a release.
pub const SUMS: &str = "SHA256SUMS";

/// The Linux archive that the verify workflow downloads for `version`.
pub fn archive_name(version: &str) -> String {
    format!("adlc-next-{version}-x86_64-unknown-linux-musl.tar.gz")
}

/// One release as the host lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub draft: bool,
    pub assets: Vec<String>,
}

/// Lists the published releases of adlc-next, newest first.
pub trait ReleaseLister {
    /// The error text says what failed and what to do next.
    fn releases(&self, top: &Path) -> Result<Vec<Release>, String>;
}

/// A version that the workflow can hold in a single-quoted YAML value and a file name.
fn valid_version(version: &str) -> bool {
    version.len() <= 64
        && version.starts_with(|c: char| c.is_ascii_digit())
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
}

/// The version that `release` lets the workflow install, if any.
fn installable(release: &Release) -> Option<&str> {
    let version = release.tag.strip_prefix('v')?;
    let has = |name: &str| release.assets.iter().any(|asset| asset == name);
    (!release.draft && valid_version(version) && has(&archive_name(version)) && has(SUMS))
        .then_some(version)
}

/// The newest release that the workflow can install. `releases` is newest first.
pub fn newest_installable(releases: &[Release]) -> Option<String> {
    releases.iter().find_map(installable).map(str::to_owned)
}

/// Whether a release lets the workflow install `version`.
pub fn can_install(releases: &[Release], version: &str) -> bool {
    releases
        .iter()
        .any(|release| installable(release) == Some(version))
}

fn lookup_refusal(message: String) -> Refusal {
    Refusal::new(
        "init-verify-release",
        message,
        "Check the network and the GitHub token (GH_TOKEN, GITHUB_TOKEN or gh auth login), then run adlc-next init --verify-ci again.",
    )
}

/// The version that `init --verify-ci` pins: the newest published release with the Linux archive.
pub fn version_to_pin(lister: &dyn ReleaseLister, top: &Path) -> Result<String, Refusal> {
    let releases = lister.releases(top).map_err(|reason| {
        lookup_refusal(format!(
            "Cannot list the releases of {RELEASE_REPOSITORY}: {reason}. No verify workflow was written."
        ))
    })?;
    newest_installable(&releases).ok_or_else(|| {
        Refusal::new(
            "init-verify-release",
            format!(
                "No published release of {RELEASE_REPOSITORY} has {} and {SUMS}, so the verify workflow could not install adlc-next. No verify workflow was written.",
                archive_name("<version>")
            ),
            "Publish a public release with the archives of release/archive.sh, then run adlc-next init --verify-ci again.",
        )
    })
}

/// The version in the workflow's `ADLC_NEXT_VERSION:` line, if there is one valid value.
pub fn pinned_version(workflow: &str) -> Option<String> {
    let mut values = workflow.lines().filter_map(|line| {
        let value = line.trim().strip_prefix("ADLC_NEXT_VERSION:")?.trim();
        let value = value
            .strip_prefix('\'')
            .and_then(|v| v.strip_suffix('\''))
            .or_else(|| value.strip_prefix('"').and_then(|v| v.strip_suffix('"')))
            .unwrap_or(value);
        Some(value.to_owned())
    });
    let value = values.next()?;
    (values.next().is_none() && valid_version(&value)).then_some(value)
}

/// The doctor line when the verify workflow is not there.
pub const ABSENT_LINE: &str = "verify-ci: absent (no CI job checks the certificate of a pull request). A run that is not certified gives a pull request that passes every check. With the job, the gate mode is warn until the base sets gate.mode to enforce. Fix: adlc-next init --verify-ci";

/// The doctor line for the verify workflow.
pub fn doctor_line(top: &Path, lister: &dyn ReleaseLister) -> String {
    let path = crate::init::VERIFY_WORKFLOW_PATH;
    let file = top.join(path);
    if std::fs::symlink_metadata(&file).is_err() {
        return ABSENT_LINE.into();
    }
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) => {
            return format!(
                "verify-ci: warning: cannot read {path}: {e}. Fix: make it a readable file"
            );
        }
    };
    let Some(version) = pinned_version(&text) else {
        return format!(
            "verify-ci: note: {path} has no single ADLC_NEXT_VERSION value, so doctor cannot check its release"
        );
    };
    match lister.releases(top) {
        Ok(releases) if can_install(&releases, &version) => {
            format!("verify-ci: present ({path}, adlc-next {version})")
        }
        Ok(_) => format!(
            "verify-ci: warning: {path} installs adlc-next {version}, but no published release v{version} has {} and {SUMS}. Fix: remove the file and run adlc-next init --verify-ci, or publish that release",
            archive_name(&version)
        ),
        Err(reason) => format!(
            "verify-ci: note: {path} installs adlc-next {version}; cannot list the releases of {RELEASE_REPOSITORY}: {reason}"
        ),
    }
}

/// The releases on GitHub. `GITHUB_API_URL` selects the API, as for the other GitHub reads.
pub struct GitHubReleases;

impl ReleaseLister for GitHubReleases {
    fn releases(&self, top: &Path) -> Result<Vec<Release>, String> {
        let api = std::env::var("GITHUB_API_URL")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "https://api.github.com".into());
        let host = crate::pull_request_step::env_token_host();
        let token = crate::github_token::lookup(&host, top)
            .map_err(|reason| format!("no GitHub token for {host} ({reason})"))?;
        let github = adlc_evidence::GitHub::new(api, RELEASE_REPOSITORY.into(), token)
            .map_err(|e| e.message.clone())?;
        let value = github
            .api_call(
                "GET",
                &format!("/repos/{RELEASE_REPOSITORY}/releases?per_page=100"),
                None,
            )
            .map_err(|e| e.message.trim_end_matches('.').to_owned())?;
        let list = value
            .as_array()
            .ok_or("GitHub returned an invalid release list")?;
        list.iter()
            .map(|release| {
                Some(Release {
                    tag: release["tag_name"].as_str()?.to_owned(),
                    draft: release["draft"].as_bool()?,
                    assets: release["assets"]
                        .as_array()?
                        .iter()
                        .map(|asset| asset["name"].as_str().map(str::to_owned))
                        .collect::<Option<_>>()?,
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(|| "GitHub returned an invalid release".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Result<Vec<Release>, String>);
    impl ReleaseLister for Fake {
        fn releases(&self, _top: &Path) -> Result<Vec<Release>, String> {
            self.0.clone()
        }
    }

    fn release(tag: &str, draft: bool, assets: &[&str]) -> Release {
        Release {
            tag: tag.into(),
            draft,
            assets: assets.iter().map(|a| (*a).into()).collect(),
        }
    }

    fn full(version: &str) -> Release {
        release(
            &format!("v{version}"),
            false,
            &[&archive_name(version), SUMS],
        )
    }

    #[test]
    fn the_newest_release_with_the_archive_and_sums_is_pinned() {
        let rows: Vec<(Vec<Release>, Option<&str>)> = vec![
            (vec![], None),
            (vec![full("2.0.0"), full("1.0.0")], Some("2.0.0")),
            // The newest release predates the archive.
            (
                vec![release("v2.0.0", false, &["adlc-next.zip"]), full("1.0.0")],
                Some("1.0.0"),
            ),
            // A draft cannot be read with the consumer repository's token.
            (
                vec![
                    release("v2.0.0", true, &[&archive_name("2.0.0"), SUMS]),
                    full("1.0.0"),
                ],
                Some("1.0.0"),
            ),
            // The archive without SHA256SUMS cannot be checked.
            (
                vec![release("v2.0.0", false, &[&archive_name("2.0.0")])],
                None,
            ),
            // The archive of another version does not count.
            (
                vec![release("v2.0.0", false, &[&archive_name("1.0.0"), SUMS])],
                None,
            ),
            // A tag that is not v<version> or that the YAML value cannot hold.
            (
                vec![release("2.0.0", false, &[&archive_name("2.0.0"), SUMS])],
                None,
            ),
            (
                vec![release(
                    "v2.0.0'x",
                    false,
                    &[&archive_name("2.0.0'x"), SUMS],
                )],
                None,
            ),
        ];
        for (releases, expected) in rows {
            assert_eq!(
                newest_installable(&releases).as_deref(),
                expected,
                "{releases:?}"
            );
            let fake = Fake(Ok(releases));
            match (version_to_pin(&fake, Path::new(".")), expected) {
                (Ok(version), Some(expected)) => assert_eq!(version, expected),
                (Err(refusal), None) => {
                    assert_eq!(refusal.code, "init-verify-release");
                    assert!(refusal.next.contains("Publish a public release"));
                }
                (other, _) => panic!("{other:?}"),
            }
        }
        let refusal = version_to_pin(&Fake(Err("offline".into())), Path::new(".")).unwrap_err();
        assert!(refusal.message.contains("offline"), "{refusal:?}");
    }

    #[test]
    fn doctor_names_a_workflow_whose_release_cannot_be_installed() {
        let scratch = crate::testutil::temp_dir("verify-release");
        let dir = scratch.to_path_buf();
        let workflow = dir.join(crate::init::VERIFY_WORKFLOW_PATH);
        std::fs::create_dir_all(workflow.parent().unwrap()).unwrap();
        let pinned = crate::init::verify_workflow("1.0.0");
        type Listed = Result<Vec<Release>, String>;
        // (workflow text, or none for no file; the release list; the start of the line)
        let rows: Vec<(Option<String>, Listed, &str)> = vec![
            (
                None,
                Ok(vec![full("1.0.0")]),
                "verify-ci: absent (no CI job checks the certificate of a pull request). A run that is not certified gives a pull request that passes every check. With the job, the gate mode is warn until the base sets gate.mode to enforce. Fix: adlc-next init --verify-ci",
            ),
            (
                Some(pinned.clone()),
                Ok(vec![full("2.0.0"), full("1.0.0")]),
                "verify-ci: present (.github/workflows/adlc-verify.yml, adlc-next 1.0.0)",
            ),
            (
                Some(pinned.clone()),
                Ok(vec![full("2.0.0"), release("v1.0.0", false, &[SUMS])]),
                "verify-ci: warning: .github/workflows/adlc-verify.yml installs adlc-next 1.0.0, but no published release v1.0.0 has",
            ),
            (
                Some(pinned.clone()),
                Err("offline".into()),
                "verify-ci: note: .github/workflows/adlc-verify.yml installs adlc-next 1.0.0; cannot list",
            ),
            (
                Some("name: owned\n".into()),
                Ok(vec![]),
                "verify-ci: note: .github/workflows/adlc-verify.yml has no single ADLC_NEXT_VERSION",
            ),
            (
                Some("env:\n  ADLC_NEXT_VERSION: \"1.0.0\"\n".into()),
                Ok(vec![full("1.0.0")]),
                "verify-ci: present (.github/workflows/adlc-verify.yml, adlc-next 1.0.0)",
            ),
        ];
        for (text, releases, expected) in rows {
            match text {
                Some(text) => std::fs::write(&workflow, text).unwrap(),
                None => {
                    let _ = std::fs::remove_file(&workflow);
                }
            }
            let line = doctor_line(&dir, &Fake(releases));
            assert!(line.starts_with(expected), "{line}");
        }
    }
}
