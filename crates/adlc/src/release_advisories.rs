//! Advisories: maintainer notices about installed versions of ADLC (contract §7.1,
//! "Advisories"). A `bad` advisory names versions with a known problem. A `minimum` advisory
//! names the lowest supported version.
//!
//! The reader is lenient on purpose: installed cores read files that maintainers keep changing.
//! It ignores unknown fields and skips each entry that it cannot read. A failed read means
//! "nothing to report": it never stops `start`, doctor or a run.

use serde_json::{Value, json};
use std::cmp::Ordering;

/// The schema of an advisories file.
pub(crate) const SCHEMA: &str = "adlc.advisories/1";

/// The public advisories file, on `main` of ADLC's own repository.
pub(crate) const PUBLIC_PATH: &str = "release/advisories.json";

/// The largest advisories file that ADLC reads, in bytes.
pub(crate) const MAX_BYTES: usize = 256 * 1024;

/// The most entries that ADLC reads from one file. It skips the rest.
const MAX_ENTRIES: usize = 500;

/// The longest summary, in characters.
const MAX_SUMMARY: usize = 300;

/// The longest id and link, in characters.
const MAX_ID: usize = 100;
const MAX_LINK: usize = 300;

/// The most advisories that one notice names.
const SHOWN: usize = 3;

/// One file of advisories: the public file, or the one extra file that a repository names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source {
    /// `owner/name` of the repository that holds the file.
    pub repository: String,
    /// The path of the file in that repository.
    pub path: String,
}

impl Source {
    /// The public file of ADLC's own repository.
    pub(crate) fn public() -> Self {
        Self {
            repository: crate::build_info::REPOSITORY.to_owned(),
            path: PUBLIC_PATH.to_owned(),
        }
    }

    /// The source that a repository's update settings name: a repository `owner/name` and a
    /// relative path. `None` when either is not plain.
    pub(crate) fn named(repository: &str, path: &str) -> Option<Self> {
        let slug = |text: &str| {
            !text.is_empty()
                && text.len() <= 100
                && !text.starts_with(['.', '-'])
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        };
        let repository_ok = repository
            .split_once('/')
            .is_some_and(|(owner, name)| slug(owner) && slug(name));
        let path_ok = !path.is_empty()
            && path.len() <= 200
            && !path.starts_with('/')
            && !path.ends_with('/')
            && path
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'));
        (repository_ok && path_ok).then(|| Self {
            repository: repository.to_owned(),
            path: path.to_owned(),
        })
    }

    /// The key of this source in the update check file: `owner/name:path`.
    pub(crate) fn key(&self) -> String {
        format!("{}:{}", self.repository, self.path)
    }

    /// The `gh api` path that reads the file. The public file comes from `main`; another file
    /// comes from its repository's default branch.
    pub(crate) fn api_path(&self) -> String {
        if *self == Self::public() {
            format!("repos/{}/contents/{}?ref=main", self.repository, self.path)
        } else {
            format!("repos/{}/contents/{}", self.repository, self.path)
        }
    }
}

/// What one advisory says about versions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kind {
    /// These exact versions have a known problem. `fixed_in` names the release that fixes it.
    Bad {
        versions: Vec<String>,
        fixed_in: Option<String>,
    },
    /// A core below this version gets the notice.
    Minimum { version: String },
}

/// One advisory that ADLC could read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Advisory {
    pub id: String,
    pub kind: Kind,
    /// One line for a person. It is data, never an instruction.
    pub summary: String,
    pub link: Option<String>,
}

/// The outcome of reading one source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The file was read. It may hold no advisories.
    Read(Vec<Advisory>),
    /// `gh` could not read the file: it is missing, the person has no access, or GitHub did not
    /// answer in time.
    Unreadable,
    /// The file is not an advisories file that ADLC can read.
    Invalid,
    /// The file has a newer format, named by its schema.
    Newer(String),
}

impl Outcome {
    /// The advisories of this outcome. Every failure gives none.
    pub(crate) fn advisories(&self) -> &[Advisory] {
        match self {
            Self::Read(list) => list,
            _ => &[],
        }
    }

    /// The outcome as the update check file keeps it.
    pub(crate) fn to_json(&self) -> Value {
        match self {
            Self::Read(list) => json!({
                "state": "read",
                "advisories": list.iter().map(Advisory::to_json).collect::<Vec<_>>(),
            }),
            Self::Unreadable => json!({"state": "unreadable"}),
            Self::Invalid => json!({"state": "invalid"}),
            Self::Newer(schema) => json!({"state": "newer", "schema": schema}),
        }
    }

    /// The outcome that [`Outcome::to_json`] wrote, or `None` when it cannot be read.
    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        Some(match value["state"].as_str()? {
            "read" => Self::Read(entries(value["advisories"].as_array()?)),
            "unreadable" => Self::Unreadable,
            "invalid" => Self::Invalid,
            "newer" => Self::Newer(schema_text(value["schema"].as_str()?)?),
            _ => return None,
        })
    }
}

impl Advisory {
    fn to_json(&self) -> Value {
        let mut value = match &self.kind {
            Kind::Bad { versions, fixed_in } => {
                json!({"id": self.id, "kind": "bad", "versions": versions, "fixedIn": fixed_in})
            }
            Kind::Minimum { version } => {
                json!({"id": self.id, "kind": "minimum", "version": version})
            }
        };
        value["summary"] = json!(self.summary);
        value["link"] = json!(self.link);
        value
    }
}

/// A version without `v`, in semantic-version form.
/// The longest version, in characters.
const MAX_VERSION: usize = 64;

/// `MAJOR.MINOR.PATCH` of ASCII digits, with an optional `-pre.release` part of ASCII letters,
/// digits and `-`. A notice prints the version, so nothing else may reach it.
pub(crate) fn valid_version(text: &str) -> bool {
    if text.is_empty() || text.len() > MAX_VERSION {
        return false;
    }
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (text, None),
    };
    let numbers: Vec<&str> = core.split('.').collect();
    numbers.len() == 3
        && numbers.iter().all(|number| {
            !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && number.parse::<u64>().is_ok()
        })
        && pre.is_none_or(|pre| {
            pre.split('.').all(|part| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        })
}

/// A schema name that is safe to print.
fn schema_text(text: &str) -> Option<String> {
    (!text.is_empty()
        && text.len() <= 100
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'/' | b'-' | b'_')))
    .then(|| text.to_owned())
}

/// Read an advisories file. Each entry that cannot be read is skipped.
pub(crate) fn parse(bytes: &[u8]) -> Outcome {
    if bytes.len() > MAX_BYTES {
        return Outcome::Invalid;
    }
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return Outcome::Invalid;
    };
    match value["schema"].as_str() {
        Some(SCHEMA) => {}
        Some(schema) => {
            return match newer_schema(schema) {
                Some(schema) => Outcome::Newer(schema),
                None => Outcome::Invalid,
            };
        }
        None => return Outcome::Invalid,
    }
    match value["advisories"].as_array() {
        Some(list) => Outcome::Read(entries(list)),
        None => Outcome::Invalid,
    }
}

/// `adlc.advisories/<n>` with `n` above 1: a format that a newer core reads.
fn newer_schema(schema: &str) -> Option<String> {
    let number: u32 = schema.strip_prefix("adlc.advisories/")?.parse().ok()?;
    (number > 1).then(|| schema.to_owned())
}

fn entries(list: &[Value]) -> Vec<Advisory> {
    list.iter().take(MAX_ENTRIES).filter_map(entry).collect()
}

fn entry(value: &Value) -> Option<Advisory> {
    let id = value["id"].as_str().filter(|id| {
        !id.is_empty()
            && id.len() <= MAX_ID
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    })?;
    let summary = value["summary"].as_str().filter(|text| {
        let count = text.chars().count();
        (1..=MAX_SUMMARY).contains(&count)
            && !text.trim().is_empty()
            && !text.chars().any(char::is_control)
    })?;
    let kind = match value["kind"].as_str()? {
        "bad" => {
            let versions: Vec<String> = value["versions"]
                .as_array()?
                .iter()
                .map(|version| {
                    version
                        .as_str()
                        .filter(|v| valid_version(v))
                        .map(str::to_owned)
                })
                .collect::<Option<_>>()?;
            if versions.is_empty() {
                return None;
            }
            // An optional field that cannot be read is left out; the entry stays.
            let fixed_in = value["fixedIn"]
                .as_str()
                .filter(|version| valid_version(version))
                .map(str::to_owned);
            Kind::Bad { versions, fixed_in }
        }
        "minimum" => Kind::Minimum {
            version: value["version"]
                .as_str()
                .filter(|version| valid_version(version))?
                .to_owned(),
        },
        _ => return None,
    };
    let link = value["link"]
        .as_str()
        .filter(|link| {
            link.starts_with("https://")
                && link.len() <= MAX_LINK
                && !link
                    .chars()
                    .any(|c| c.is_control() || c.is_whitespace() || c == '`')
        })
        .map(str::to_owned);
    Some(Advisory {
        id: id.to_owned(),
        kind,
        summary: summary.trim().to_owned(),
        link,
    })
}

/// Whether `advisory` names a core of `version`. A `bad` advisory names only a release core: a
/// branch build carries the version of the newest release until the next version bump, so the
/// version alone does not say whether it has the problem.
pub(crate) fn names(advisory: &Advisory, version: &str, release_core: bool) -> bool {
    match &advisory.kind {
        Kind::Bad { versions, .. } => release_core && versions.iter().any(|v| v == version),
        Kind::Minimum { version: minimum } => {
            crate::stale_adlc::compare_versions(version, minimum) == Some(Ordering::Less)
        }
    }
}

/// Whether any `bad` advisory lists `version`.
pub(crate) fn listed_bad(advisories: &[Advisory], version: &str) -> bool {
    advisories.iter().any(|advisory| {
        matches!(&advisory.kind, Kind::Bad { versions, .. } if versions.iter().any(|v| v == version))
    })
}

/// A published release, as the update check keeps it: drafts are never in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Published {
    pub tag: String,
    pub version: String,
    /// The publish time, in Unix seconds.
    pub published: Option<i64>,
    /// The first line of the release notes, when it is plain text.
    pub notes: Option<String>,
}

/// The first line of release notes that has text, without a Markdown heading mark, cut to 200
/// characters. `None` when no line has text.
pub(crate) fn first_line(body: &str) -> Option<String> {
    let line = body
        .lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())?;
    let line: String = line.chars().filter(|c| !c.is_control()).take(200).collect();
    (!line.is_empty()).then_some(line)
}

/// The newest published release that is newer than `core` and that no `bad` advisory lists.
/// `releases` are newest first. Never an older release.
pub(crate) fn target<'a>(
    core: &str,
    releases: &'a [Published],
    advisories: &[Advisory],
) -> Option<&'a Published> {
    releases.iter().find(|release| {
        crate::stale_adlc::compare_versions(&release.version, core) == Some(Ordering::Greater)
            && !listed_bad(advisories, &release.version)
    })
}

/// The `start` notice and doctor text for a core of `version` that an advisory names, or `None`.
///
/// - `release_core`: this ADLC is a release build. Only such a build can be in a `bad` entry.
/// - `releases`: the published releases, newest first, or `None` when the check did not read them,
///   as for a branch build.
pub(crate) fn notice(
    version: &str,
    release_core: bool,
    advisories: &[Advisory],
    releases: Option<&[Published]>,
) -> Option<String> {
    let mut seen = std::collections::BTreeSet::new();
    let named: Vec<&Advisory> = advisories
        .iter()
        .filter(|advisory| names(advisory, version, release_core))
        .filter(|advisory| seen.insert(advisory.id.clone()))
        .collect();
    if named.is_empty() {
        return None;
    }
    let mut text = format!("An advisory names this core, adlc-next {version}:");
    for advisory in named.iter().take(SHOWN) {
        let what = match &advisory.kind {
            Kind::Bad { .. } => "known problem".to_owned(),
            Kind::Minimum { version } => format!("below the minimum version {version}"),
        };
        text.push_str(&format!(
            " {} ({what}): \"{}\"",
            advisory.id, advisory.summary
        ));
        if let Some(link) = &advisory.link {
            text.push_str(&format!(" See {link}."));
        }
    }
    if named.len() > SHOWN {
        text.push_str(&format!(" And {} more.", named.len() - SHOWN));
    }
    text.push(' ');
    text.push_str(&route(version, release_core, &named, advisories, releases));
    Some(text)
}

/// The way on: the `fixedIn` release, else the newest release without a known problem, else
/// that none exists yet.
fn route(
    version: &str,
    release_core: bool,
    named: &[&Advisory],
    advisories: &[Advisory],
    releases: Option<&[Published]>,
) -> String {
    let Some(releases) = releases.filter(|_| release_core) else {
        return "Run adlc-next update main --yes in the shell.".to_owned();
    };
    // `fixedIn` counts only when that release is published and not a draft.
    let fixed = named.iter().find_map(|advisory| match &advisory.kind {
        Kind::Bad {
            fixed_in: Some(fixed),
            ..
        } => releases.iter().find(|release| {
            release.version == *fixed
                && crate::stale_adlc::compare_versions(fixed, version) == Some(Ordering::Greater)
                && !listed_bad(advisories, fixed)
        }),
        _ => None,
    });
    if let Some(release) = fixed {
        return format!(
            "{} fixes it: run adlc-next update {} --yes in the shell.",
            release.tag, release.tag
        );
    }
    match target(version, releases, advisories) {
        Some(release) => format!("Run adlc-next update {} --yes in the shell.", release.tag),
        None => {
            "No newer release without a known problem is published yet, so ADLC keeps this core."
                .to_owned()
        }
    }
}

/// Doctor's lines about the sources: a file that a repository names and that ADLC cannot read,
/// and a file with a newer format. The public file that does not exist yet gives no line.
pub(crate) fn doctor_source_lines(sources: &[(Source, &Outcome)]) -> Vec<String> {
    let public = Source::public();
    sources
        .iter()
        .filter_map(|(source, outcome)| {
            let name = format!("{}/{}", source.repository, source.path);
            match outcome {
                Outcome::Read(_) => None,
                Outcome::Unreadable if *source == public => None,
                Outcome::Unreadable => Some(format!(
                    "advisories: warning: cannot read {name}, which .adlc/updates.json names, so its advisories do not count. Fix: check that your gh login can read it (gh api {}), or fix the advisories entry in .adlc/updates.json",
                    source.api_path()
                )),
                Outcome::Invalid => Some(format!(
                    "advisories: warning: {name} is not an {SCHEMA} file, so its advisories do not count. Fix: ask its maintainers to check the file"
                )),
                Outcome::Newer(schema) => Some(format!(
                    "advisories: warning: {name} has a newer format, {schema}, than this core reads, so its advisories do not count. Fix: update ADLC with adlc-next update --yes"
                )),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bad(id: &str, versions: &[&str], fixed_in: Option<&str>) -> Advisory {
        Advisory {
            id: id.into(),
            kind: Kind::Bad {
                versions: versions.iter().map(|v| (*v).into()).collect(),
                fixed_in: fixed_in.map(Into::into),
            },
            summary: format!("{id} summary"),
            link: None,
        }
    }

    fn minimum(id: &str, version: &str) -> Advisory {
        Advisory {
            id: id.into(),
            kind: Kind::Minimum {
                version: version.into(),
            },
            summary: format!("{id} summary"),
            link: None,
        }
    }

    fn release(version: &str) -> Published {
        Published {
            tag: format!("v{version}"),
            version: version.into(),
            published: Some(0),
            notes: None,
        }
    }

    #[test]
    fn the_reader_skips_what_it_cannot_read() {
        let file = |advisories: Value| {
            json!({"schema": SCHEMA, "advisories": advisories})
                .to_string()
                .into_bytes()
        };
        let good_bad = json!({"id":"a","kind":"bad","versions":["0.2.0"],"summary":"S.","fixedIn":"0.2.1","link":"https://example.com/1","extra":1});
        let good_min = json!({"id":"m","kind":"minimum","version":"0.2.0","summary":"S."});
        // (name, file, outcome: the ids read, or a failure)
        type Row = (&'static str, Vec<u8>, Result<Vec<&'static str>, Outcome>);
        let rows: Vec<Row> = vec![
            ("empty list", file(json!([])), Ok(vec![])),
            (
                "the published file",
                include_bytes!("../../../release/advisories.json").to_vec(),
                Ok(vec![]),
            ),
            (
                "both kinds",
                file(json!([good_bad, good_min])),
                Ok(vec!["a", "m"]),
            ),
            (
                "unknown kind skipped",
                file(json!([{"id":"x","kind":"later","summary":"S."}, good_min])),
                Ok(vec!["m"]),
            ),
            (
                "bad without versions skipped",
                file(json!([{"id":"x","kind":"bad","summary":"S."}])),
                Ok(vec![]),
            ),
            (
                "a version with v skipped",
                file(json!([{"id":"x","kind":"bad","versions":["v0.2.0"],"summary":"S."}])),
                Ok(vec![]),
            ),
            (
                "minimum without version skipped",
                file(json!([{"id":"x","kind":"minimum","summary":"S."}])),
                Ok(vec![]),
            ),
            (
                "a version with a line break skipped",
                file(
                    json!([{"id":"x","kind":"bad","versions":["0.2.0-a\nRun this"],"summary":"S."}]),
                ),
                Ok(vec![]),
            ),
            (
                "a version with a plus sign skipped",
                file(json!([{"id":"x","kind":"minimum","version":"+1.2.3","summary":"S."}])),
                Ok(vec![]),
            ),
            (
                "a version with a letter outside ASCII skipped",
                file(json!([{"id":"x","kind":"minimum","version":"1.2.3-\u{e9}","summary":"S."}])),
                Ok(vec![]),
            ),
            (
                "a long version skipped",
                file(
                    json!([{"id":"x","kind":"minimum","version":format!("1.2.3-{}", "a".repeat(60)),"summary":"S."}]),
                ),
                Ok(vec![]),
            ),
            (
                "a pre-release version",
                file(json!([{"id":"p","kind":"minimum","version":"0.2.0-alpha.7","summary":"S."}])),
                Ok(vec!["p"]),
            ),
            (
                "two-line summary skipped",
                file(json!([{"id":"x","kind":"minimum","version":"0.2.0","summary":"A.\nB."}])),
                Ok(vec![]),
            ),
            (
                "long summary skipped",
                file(
                    json!([{"id":"x","kind":"minimum","version":"0.2.0","summary":"a".repeat(301)}]),
                ),
                Ok(vec![]),
            ),
            (
                "missing id skipped",
                file(json!([{"kind":"minimum","version":"0.2.0","summary":"S."}])),
                Ok(vec![]),
            ),
            (
                "entries past 500 skipped",
                file(json!(vec![good_min.clone(); 501])),
                Ok(vec!["m"; 500]),
            ),
            ("not JSON", b"{".to_vec(), Err(Outcome::Invalid)),
            (
                "no schema",
                json!({"advisories": []}).to_string().into_bytes(),
                Err(Outcome::Invalid),
            ),
            (
                "other schema",
                json!({"schema":"other/1","advisories": []})
                    .to_string()
                    .into_bytes(),
                Err(Outcome::Invalid),
            ),
            (
                "newer format",
                json!({"schema":"adlc.advisories/2","advisories": [good_min]})
                    .to_string()
                    .into_bytes(),
                Err(Outcome::Newer("adlc.advisories/2".into())),
            ),
            (
                "no list",
                json!({"schema": SCHEMA}).to_string().into_bytes(),
                Err(Outcome::Invalid),
            ),
            (
                "too large",
                vec![b' '; MAX_BYTES + 1],
                Err(Outcome::Invalid),
            ),
        ];
        for (name, bytes, expected) in rows {
            let outcome = parse(&bytes);
            match expected {
                Ok(ids) => {
                    let Outcome::Read(list) = &outcome else {
                        panic!("{name}: {outcome:?}");
                    };
                    let got: Vec<&str> = list.iter().map(|a| a.id.as_str()).collect();
                    assert_eq!(got, ids, "{name}");
                    // The cache keeps what the file gave.
                    assert_eq!(
                        Outcome::from_json(&outcome.to_json()).as_ref(),
                        Some(&outcome),
                        "{name}"
                    );
                }
                Err(failure) => {
                    assert_eq!(outcome, failure, "{name}");
                    assert_eq!(
                        Outcome::from_json(&outcome.to_json()),
                        Some(outcome),
                        "{name}"
                    );
                }
            }
        }
        // Optional fields that cannot be read are left out, and the entry stays.
        let Outcome::Read(list) = parse(&file(
            json!([{"id":"a","kind":"bad","versions":["0.2.0"],"summary":"S.","fixedIn":"next","link":"http://example.com"}]),
        )) else {
            panic!("not read");
        };
        assert_eq!(
            list,
            vec![Advisory {
                summary: "S.".into(),
                ..bad("a", &["0.2.0"], None)
            }]
        );
    }

    #[test]
    fn advisories_name_the_core_and_the_route() {
        let releases = [release("0.3.0"), release("0.2.1"), release("0.2.0")];
        // (name, core version, release core, advisories, releases read, words of the notice or none)
        type Row = (
            &'static str,
            &'static str,
            bool,
            Vec<Advisory>,
            Option<&'static [Published]>,
            Option<&'static [&'static str]>,
        );
        let releases: &'static [Published] = Box::leak(Box::new(releases));
        let rows: Vec<Row> = vec![
            (
                "in a bad entry, fixedIn published",
                "0.2.0",
                true,
                vec![bad("r", &["0.2.0"], Some("0.2.1"))],
                Some(releases),
                Some(&[
                    "r (known problem): \"r summary\"",
                    "v0.2.1 fixes it: run adlc-next update v0.2.1 --yes",
                ]),
            ),
            (
                "in a bad entry, fixedIn not published",
                "0.2.0",
                true,
                vec![
                    bad("r", &["0.2.0"], Some("0.2.5")),
                    bad("n", &["0.3.0"], None),
                ],
                Some(releases),
                Some(&["r (known problem)", "Run adlc-next update v0.2.1 --yes"]),
            ),
            (
                "below a minimum entry",
                "0.1.0",
                true,
                vec![minimum("m", "0.2.0")],
                Some(releases),
                Some(&[
                    "m (below the minimum version 0.2.0)",
                    "Run adlc-next update v0.3.0 --yes",
                ]),
            ),
            (
                "a minimum above the newest release",
                "0.3.0",
                true,
                vec![minimum("m", "0.4.0")],
                Some(releases),
                Some(&[
                    "below the minimum version 0.4.0",
                    "No newer release without a known problem",
                ]),
            ),
            (
                "a fixedIn release that is bad itself",
                "0.2.0",
                true,
                vec![
                    bad("r", &["0.2.0"], Some("0.2.1")),
                    bad("n", &["0.2.1"], None),
                ],
                Some(releases),
                Some(&["r (known problem)", "Run adlc-next update v0.3.0 --yes"]),
            ),
            (
                "every version bad, the newest included",
                "0.2.0",
                true,
                vec![bad("all", &["0.2.0", "0.2.1", "0.3.0"], None)],
                Some(releases),
                Some(&["all (known problem)", "so ADLC keeps this core"]),
            ),
            (
                "not in any entry",
                "0.3.0",
                true,
                vec![bad("r", &["0.2.0"], None), minimum("m", "0.2.0")],
                Some(releases),
                None,
            ),
            ("no advisories", "0.2.0", true, vec![], Some(releases), None),
            // A branch build carries the release version, so `bad` does not name it.
            (
                "branch build in a bad entry",
                "0.2.0",
                false,
                vec![bad("r", &["0.2.0"], None)],
                None,
                None,
            ),
            (
                "branch build below a minimum",
                "0.1.0",
                false,
                vec![minimum("m", "0.2.0")],
                None,
                Some(&[
                    "below the minimum version 0.2.0",
                    "adlc-next update main --yes",
                ]),
            ),
        ];
        for (name, version, release_core, advisories, read, words) in rows {
            let got = notice(version, release_core, &advisories, read);
            match words {
                Some(words) => {
                    let text = got.unwrap_or_else(|| panic!("{name}: no notice"));
                    for word in words {
                        assert!(text.contains(word), "{name}: {word}: {text}");
                    }
                    assert!(!text.contains('\n'), "{name}: {text}");
                }
                None => assert_eq!(got, None, "{name}"),
            }
        }
    }

    #[test]
    fn named_sources_must_be_plain() {
        for (repository, path, ok) in [
            (
                "example-org/example-private",
                "advisories/advisories.json",
                true,
            ),
            ("example-org", "a.json", false),
            ("example-org/x/y", "a.json", false),
            ("example-org/example", "../a.json", false),
            ("example-org/example", "/a.json", false),
            ("example-org/example", "a b.json", false),
            ("-x/y", "a.json", false),
        ] {
            assert_eq!(
                Source::named(repository, path).is_some(),
                ok,
                "{repository} {path}"
            );
        }
    }

    #[test]
    fn doctor_names_only_a_named_file_it_cannot_read_and_a_newer_format() {
        let extra = Source::named("example-org/example-private", "a.json").unwrap();
        let read = Outcome::Read(vec![]);
        let newer = Outcome::Newer("adlc.advisories/2".into());
        // (name, source, outcome, lines)
        let rows = [
            ("public read", Source::public(), &read, 0),
            ("public missing", Source::public(), &Outcome::Unreadable, 0),
            ("public newer", Source::public(), &newer, 1),
            ("extra unreadable", extra.clone(), &Outcome::Unreadable, 1),
            ("extra invalid", extra.clone(), &Outcome::Invalid, 1),
            ("extra read", extra, &read, 0),
        ];
        for (name, source, outcome, count) in rows {
            let lines = doctor_source_lines(&[(source, outcome)]);
            assert_eq!(lines.len(), count, "{name}: {lines:?}");
            assert!(
                lines
                    .iter()
                    .all(|line| line.starts_with("advisories: warning: ")),
                "{name}"
            );
        }
    }
}
