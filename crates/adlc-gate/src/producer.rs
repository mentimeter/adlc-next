//! Producer disclosure: the build that wrote each statement, and whether policy requires
//! an official release. Disclosure is not proof: a fork can write any value here, and the
//! signature makes a forgery attributable.
use crate::{comment::Comments, policy::BasePolicy, report};
use adlc_evidence::{
    Error, GitHub, Secret, Statement,
    release::{self, Release},
};
use std::cmp::Ordering;
use std::collections::BTreeMap;

pub(crate) struct Notice {
    /// The line in the plain-text report.
    pub report: String,
    /// The line in the pull request status comment.
    pub comment: String,
}

impl Notice {
    fn same(text: String) -> Self {
        Self {
            comment: text.clone(),
            report: text,
        }
    }
}

pub(crate) struct ProducerCheck {
    /// Lines that warn without changing the verdict.
    pub warnings: Vec<Notice>,
    /// Lines that fail the gate in every mode.
    pub violations: Vec<Notice>,
}

struct BuildParts<'a> {
    version: &'a str,
    commit: &'a str,
}

/// Parses `<version>+commit.<sha>` with the build identity rule.
fn parse_build(build: &str) -> Option<BuildParts<'_>> {
    let (version, commit) = build.split_once("+commit.")?;
    (release::valid_version(version) && adlc_evidence::object_id(commit))
        .then_some(BuildParts { version, commit })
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

fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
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

/// Whether `version` is a version that `gate.minToolVersion` accepts.
pub(crate) fn valid_min_version(version: &str) -> bool {
    parse_version(version).is_some()
}

fn parse_release(value: &serde_json::Value) -> Option<Release> {
    Some(Release {
        tag: value["tag_name"].as_str()?.to_owned(),
        draft: value["draft"].as_bool()?,
        assets: value["assets"]
            .as_array()?
            .iter()
            .map(|asset| asset["name"].as_str().map(str::to_owned))
            .collect::<Option<_>>()?,
    })
}

/// The commit of the published release tag `v<version>`, by the release rule, or `None`
/// when no published installable release has that tag or the tag does not resolve.
pub(crate) fn release_tag_commit(github: &GitHub, version: &str) -> Result<Option<String>, Error> {
    if !release::valid_version(version) {
        return Ok(None);
    }
    let value = github.api_call(
        "GET",
        &format!(
            "/repos/{}/releases?per_page=100",
            release::RELEASE_REPOSITORY
        ),
        None,
    )?;
    let list = value.as_array().ok_or_else(|| {
        Error::new(
            "GitHub returned an invalid release list.",
            "Check access to the adlc-next releases, then rerun the job.",
        )
    })?;
    let releases = list
        .iter()
        .map(parse_release)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            Error::new(
                "GitHub returned an invalid release.",
                "Check access to the adlc-next releases, then rerun the job.",
            )
        })?;
    if !release::can_install(&releases, version) {
        return Ok(None);
    }
    let tag = format!("v{version}");
    match github.api_call(
        "GET",
        &format!("/repos/{}/commits/{tag}", release::RELEASE_REPOSITORY),
        None,
    ) {
        Ok(value) => {
            let sha = value["sha"]
                .as_str()
                .filter(|sha| adlc_evidence::object_id(sha))
                .ok_or_else(|| {
                    Error::new(
                        "GitHub returned an invalid release tag commit.",
                        "Check access to the adlc-next releases, then rerun the job.",
                    )
                })?;
            Ok(Some(sha.to_owned()))
        }
        Err(error) if error.message.contains("HTTP 404") => Ok(None),
        Err(error) => Err(error),
    }
}

/// Checks producer disclosure and the version floor for the statements of a chain.
pub(crate) fn check(
    statements: &[Statement],
    policy: &BasePolicy,
    comments: &dyn Comments,
    redactor: &Secret,
) -> ProducerCheck {
    let mut out = ProducerCheck {
        warnings: Vec::new(),
        violations: Vec::new(),
    };
    let require_official = policy.require_official_build;
    let mut seen_tools: Vec<(String, Option<String>)> = Vec::new();
    let mut seen_versions: Vec<String> = Vec::new();
    let mut lookups: BTreeMap<String, Result<Option<String>, Error>> = BTreeMap::new();
    let name = |value: &str| report::name(&redactor.scrub(value));
    let report_issue = |out: &mut ProducerCheck, message: Notice| {
        if require_official {
            out.violations.push(message);
        } else {
            out.warnings.push(message);
        }
    };
    for statement in statements {
        let tool = &statement.predicate.tool;
        let key = (tool.version.clone(), tool.build.clone());
        if seen_tools.contains(&key) {
            continue;
        }
        seen_tools.push(key);
        match &tool.build {
            None => {
                let message = if require_official {
                    format!(
                        "Producer disclosure: adlc-next {} wrote statements without tool.build (gate.requireOfficialBuild). Update adlc-next to a published release, then certify in a new run.",
                        name(&tool.version)
                    )
                } else {
                    format!(
                        "Producer disclosure: adlc-next {} wrote statements without tool.build; a local, branch or fork build may have written them.",
                        name(&tool.version)
                    )
                };
                report_issue(&mut out, Notice::same(message));
            }
            Some(build) => match parse_build(build).filter(|parsed| parsed.version == tool.version)
            {
                None => {
                    let message = if require_official {
                        format!(
                            "Producer disclosure: build {} is not an official adlc-next {} release build (gate.requireOfficialBuild). Update adlc-next to a published release, then certify in a new run.",
                            name(build),
                            name(&tool.version)
                        )
                    } else {
                        format!(
                            "Producer disclosure: build {} is not an official adlc-next {} release build; a local or fork build may have written the statement.",
                            name(build),
                            name(&tool.version)
                        )
                    };
                    report_issue(&mut out, Notice::same(message));
                }
                Some(parsed) => {
                    let lookup = lookups
                        .entry(tool.version.clone())
                        .or_insert_with(|| comments.release_tag_commit(&tool.version));
                    match lookup {
                        Err(error) => {
                            let reason = redactor.scrub(error.message.trim_end_matches('.'));
                            let message = if require_official {
                                format!(
                                    "Producer disclosure: cannot check whether build {} is an official adlc-next release: {reason} (gate.requireOfficialBuild). Fix the release lookup, or set gate.requireOfficialBuild to false on the base branch.",
                                    name(build)
                                )
                            } else {
                                format!(
                                    "Producer disclosure: cannot check whether build {} is an official adlc-next release: {reason}.",
                                    name(build)
                                )
                            };
                            report_issue(&mut out, Notice::same(message));
                        }
                        Ok(Some(commit)) if commit == parsed.commit => {}
                        Ok(Some(commit)) => {
                            let tag = name(&format!("v{}", redactor.scrub(&tool.version)));
                            let message = if require_official {
                                Notice {
                                    report: format!(
                                        "Producer disclosure: build {} is not the commit of release tag {} ({}) (gate.requireOfficialBuild). Update adlc-next to a published release, then certify in a new run.",
                                        name(build),
                                        tag,
                                        name(commit)
                                    ),
                                    comment: format!(
                                        "Producer disclosure: this is not the published {tag} release build (gate.requireOfficialBuild). Update adlc-next to a published release, then certify in a new run."
                                    ),
                                }
                            } else {
                                Notice {
                                    report: format!(
                                        "Producer disclosure: build {} is not the commit of release tag {} ({}); a local or fork build may have written the statement.",
                                        name(build),
                                        tag,
                                        name(commit)
                                    ),
                                    comment: format!(
                                        "Producer disclosure: this is not the published {tag} release build; a local or fork build may have written the statement."
                                    ),
                                }
                            };
                            report_issue(&mut out, message);
                        }
                        Ok(None) => {
                            let message = if require_official {
                                format!(
                                    "Producer disclosure: build {} is not an official adlc-next {} release (gate.requireOfficialBuild). Update adlc-next to a published release, then certify in a new run.",
                                    name(build),
                                    name(&tool.version)
                                )
                            } else {
                                format!(
                                    "Producer disclosure: build {} is not an official adlc-next {} release; a local or fork build may have written the statement.",
                                    name(build),
                                    name(&tool.version)
                                )
                            };
                            report_issue(&mut out, Notice::same(message));
                        }
                    }
                }
            },
        }
        if let Some(min) = &policy.min_tool_version
            && !seen_versions.contains(&tool.version)
        {
            seen_versions.push(tool.version.clone());
            let below = match (parse_version(&tool.version), parse_version(min)) {
                (Some(_), Some(_)) => compare_versions(&tool.version, min) == Some(Ordering::Less),
                _ => true,
            };
            if below {
                let message = format!(
                    "Producer disclosure: adlc-next {} is below gate.minToolVersion {}; update adlc-next and add the missing step in a feedback round.",
                    name(&tool.version),
                    name(min)
                );
                report_issue(&mut out, Notice::same(message));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_order_and_build_shape_follow_the_release_rules() {
        for (a, b, order) in [
            ("0.1.0-alpha.6", "0.1.0-alpha.6", Ordering::Equal),
            ("0.1.0-alpha.10", "0.1.0-alpha.9", Ordering::Greater),
            ("0.1.0", "0.1.0-alpha.9", Ordering::Greater),
            ("1.0.0", "0.2.0", Ordering::Greater),
        ] {
            assert_eq!(compare_versions(a, b), Some(order), "{a} vs {b}");
        }
        for bad in ["", "1.0", "1.x.0", "1.0.0-"] {
            assert!(!valid_min_version(bad), "{bad}");
        }
        let sha = "a".repeat(40);
        assert_eq!(
            parse_build(&format!("1.0.0+commit.{sha}")).map(|p| (p.version, p.commit)),
            Some(("1.0.0", sha.as_str()))
        );
        for bad in [
            "1.0.0".to_owned(),
            format!("1.0.0+commit.{}", "A".repeat(40)),
            format!("1.0.0+binary.{}", "a".repeat(40)),
            "1.0.0+commit.abc".to_owned(),
        ] {
            assert!(parse_build(&bad).is_none(), "{bad}");
        }
    }
}
