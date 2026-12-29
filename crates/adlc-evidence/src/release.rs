//! The rule for which adlc-next release a workflow may install.
use std::cmp::Ordering;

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

/// Semantic versions of the crate: `MAJOR.MINOR.PATCH`, optional `-pre.release`, and
/// ignored build metadata after `+`.
type SemVer<'a> = ([u64; 3], Vec<&'a str>);

fn parse_version(version: &str) -> Option<SemVer<'_>> {
    let version = version.split_once('+').map_or(version, |(core, _)| core);
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, pre.split('.').collect::<Vec<_>>()),
        None => (version, Vec::new()),
    };
    if pre.iter().any(|part| {
        part.is_empty()
            || !part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    }) {
        return None;
    }
    let mut numbers = core.split('.');
    let mut out = [0u64; 3];
    for slot in &mut out {
        let part = numbers.next()?;
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    numbers.next().is_none().then_some((out, pre))
}

/// Compares two semantic version numbers. Build metadata after `+` is ignored.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (a_core, a_pre) = parse_version(a)?;
    let (b_core, b_pre) = parse_version(b)?;
    Some(
        a_core
            .cmp(&b_core)
            .then_with(|| match (a_pre.is_empty(), b_pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (x, y) in a_pre.iter().zip(&b_pre) {
                        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                            (Ok(x), Ok(y)) => x.cmp(&y),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => x.cmp(y),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                    a_pre.len().cmp(&b_pre.len())
                }
            }),
    )
}

/// Whether `version` is a semantic version number.
pub fn valid_semver(version: &str) -> bool {
    parse_version(version).is_some()
}
