//! The rule for which adlc-next release a workflow may install.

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

/// A version that the workflow can hold in a single-quoted YAML value and a file name.
pub fn valid_version(version: &str) -> bool {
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
