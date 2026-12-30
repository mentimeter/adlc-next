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
    /// Lines about a listed builder's local build, shown only in the folded disclosures.
    pub disclosures: Vec<Notice>,
    /// Lines that fail the gate in every mode.
    pub violations: Vec<Notice>,
}

struct BuildParts<'a> {
    version: &'a str,
    commit: &'a str,
}

fn valid_builder_login(login: &str) -> bool {
    crate::comment::valid_login(login)
}

/// Parses `ADLC_BUILDERS`: a JSON array with single or double quotes, or a comma list.
/// An empty value lists no builder and is not an error. `None` when the value is invalid.
pub(crate) fn parse_builders(raw: &str) -> Option<Vec<String>> {
    let text = raw.trim();
    if text.is_empty() {
        return Some(Vec::new());
    }
    let content = if text.starts_with('[') || text.ends_with(']') {
        if !(text.starts_with('[') && text.ends_with(']')) {
            return None;
        }
        text[1..text.len() - 1].trim()
    } else {
        text
    };
    if content.is_empty() {
        return Some(Vec::new());
    }
    let mut logins: Vec<String> = Vec::new();
    for part in content.split(',') {
        let part = part.trim();
        let login = if let Some(rest) = part.strip_prefix('\'') {
            rest.strip_suffix('\'')?
        } else if let Some(rest) = part.strip_prefix('"') {
            rest.strip_suffix('"')?
        } else {
            part
        };
        if !valid_builder_login(login) {
            return None;
        }
        if !logins.iter().any(|known| known.eq_ignore_ascii_case(login)) {
            logins.push(login.to_owned());
        }
    }
    Some(logins)
}

fn build_issue(out: &mut ProducerCheck, require_official: bool, listed: bool, message: Notice) {
    if listed {
        out.disclosures.push(message);
    } else if require_official {
        out.violations.push(message);
    } else {
        out.warnings.push(message);
    }
}

fn report_issue(out: &mut ProducerCheck, require_official: bool, message: Notice) {
    if require_official {
        out.violations.push(message);
    } else {
        out.warnings.push(message);
    }
}

/// Parses `<version>+commit.<sha>` with the build identity rule.
fn parse_build(build: &str) -> Option<BuildParts<'_>> {
    let (version, commit) = build.split_once("+commit.")?;
    (release::valid_version(version) && adlc_evidence::object_id(commit))
        .then_some(BuildParts { version, commit })
}

/// Whether `version` is a version that `gate.minToolVersion` accepts.
pub(crate) fn valid_min_version(version: &str) -> bool {
    release::valid_semver(version)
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
///
/// A build counts as a listed builder's only when each of its statements has a certified,
/// non-delegated signature and its commit is verified by a listed GitHub login. An absent or
/// unofficial build of a listed builder goes to the folded disclosures, also under
/// `gate.requireOfficialBuild`. The version floor keeps its rule.
pub(crate) fn check(
    statements: &[Statement],
    commits: &[String],
    signatures: &[(adlc_evidence::Outcome, Option<String>)],
    policy: &BasePolicy,
    comments: &dyn Comments,
    redactor: &Secret,
    builders: Option<&str>,
) -> ProducerCheck {
    let mut out = ProducerCheck {
        warnings: Vec::new(),
        disclosures: Vec::new(),
        violations: Vec::new(),
    };
    let require_official = policy.require_official_build;
    let (builder_logins, invalid_builders) = match builders {
        Some(raw) => match parse_builders(raw) {
            Some(logins) => (logins, false),
            None => (Vec::new(), true),
        },
        None => (Vec::new(), false),
    };
    if invalid_builders {
        out.warnings.push(Notice::same(
            "ADLC_BUILDERS is not a list of GitHub logins; set it to a JSON array or comma list of logins, such as ['bot-builder']. Every local build stays a visible warning."
                .into(),
        ));
    }
    let mut seen_tools: Vec<(String, Option<String>)> = Vec::new();
    let mut seen_versions: Vec<String> = Vec::new();
    let mut lookups: BTreeMap<String, Result<Option<String>, Error>> = BTreeMap::new();
    let name = |value: &str| report::name(&redactor.scrub(value));
    for statement in statements {
        let tool = &statement.predicate.tool;
        let key = (tool.version.clone(), tool.build.clone());
        if seen_tools.contains(&key) {
            continue;
        }
        seen_tools.push(key.clone());
        let listed = !builder_logins.is_empty()
            && statements
                .iter()
                .enumerate()
                .filter(|(_, candidate)| {
                    candidate.predicate.tool.version == key.0
                        && candidate.predicate.tool.build == key.1
                })
                .all(|(index, _)| {
                    signatures.get(index).is_some_and(|(outcome, delegation)| {
                        *outcome == adlc_evidence::Outcome::Certified && delegation.is_none()
                    }) && commits.get(index).is_some_and(|commit| {
                        comments
                            .verified_committer(commit)
                            .ok()
                            .is_some_and(|login| {
                                builder_logins
                                    .iter()
                                    .any(|builder| builder.eq_ignore_ascii_case(&login))
                            })
                    })
                });
        let required = require_official && !listed;
        match &tool.build {
            None => {
                let message = if required {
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
                build_issue(&mut out, require_official, listed, Notice::same(message));
            }
            Some(build) => match parse_build(build).filter(|parsed| parsed.version == tool.version)
            {
                None => {
                    let message = if required {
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
                    build_issue(&mut out, require_official, listed, Notice::same(message));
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
                            report_issue(&mut out, require_official, Notice::same(message));
                        }
                        Ok(Some(commit)) if commit == parsed.commit => {}
                        Ok(Some(commit)) => {
                            let tag = name(&format!("v{}", redactor.scrub(&tool.version)));
                            let message = if required {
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
                                        "Producer disclosure: {} is not the commit of release tag {tag}; a local or fork build may have written the statement.",
                                        name(&format!(
                                            "build {}+commit.{}",
                                            parsed.version, parsed.commit
                                        ))
                                    ),
                                }
                            };
                            build_issue(&mut out, require_official, listed, message);
                        }
                        Ok(None) => {
                            let message = if required {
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
                            build_issue(&mut out, require_official, listed, Notice::same(message));
                        }
                    }
                }
            },
        }
        if let Some(min) = &policy.min_tool_version
            && !seen_versions.contains(&tool.version)
        {
            seen_versions.push(tool.version.clone());
            let below = match (
                release::valid_semver(&tool.version),
                release::valid_semver(min),
            ) {
                (true, true) => {
                    release::compare_versions(&tool.version, min) == Some(Ordering::Less)
                }
                _ => true,
            };
            if below {
                let message = format!(
                    "Producer disclosure: adlc-next {} is below gate.minToolVersion {}; update adlc-next and add the missing step in a feedback round.",
                    name(&tool.version),
                    name(min)
                );
                report_issue(&mut out, require_official, Notice::same(message));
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
            assert_eq!(release::compare_versions(a, b), Some(order), "{a} vs {b}");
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
            format!("1.0.0+commit.{}`\n@team", sha),
            format!("1.0.0`@team+commit.{sha}"),
            format!("1.0.0\n@team+commit.{sha}"),
            format!("1.0.0 <b>@team</b>+commit.{sha}"),
        ] {
            assert!(parse_build(&bad).is_none(), "{bad}");
        }
        for (raw, expected) in [
            ("build 1.0.0+commit.abc", "`build 1.0.0+commit.abc`"),
            ("build `x`", "`build 'x'`"),
            ("build\nx", "`buildx`"),
            ("build @team", "`build ＠team`"),
        ] {
            let escaped = report::name(raw);
            assert_eq!(escaped, expected, "{raw}");
            assert!(!escaped.contains('`') || escaped.matches('`').count() == 2);
            assert!(!escaped.contains('@'), "{raw}");
            assert!(!escaped.contains('\n'), "{raw}");
        }
        for (login, valid) in [
            ("builder-login", true),
            ("builder-login[bot]", true),
            ("-builder", false),
            ("builder-", false),
            ("-", false),
            ("--", false),
        ] {
            assert_eq!(valid_builder_login(login), valid, "{login}");
        }
    }
}
