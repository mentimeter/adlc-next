//! Read a whole-request GitHub pull request link for a retroactive run.
use std::{path::Path, time::Instant};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Reference<'a> {
    pub repository: &'a str,
    pub number: u64,
}

/// A supported link must be the whole request, apart from surrounding whitespace.
pub(crate) fn parse(request: &str) -> Option<Reference<'_>> {
    let path = request.trim().strip_prefix(super::HOST)?;
    let (repository, tail) = super::slug(path)?;
    let tail = tail.strip_prefix("/pull/")?;
    let (number, suffix) = tail.split_at(tail.bytes().take_while(u8::is_ascii_digit).count());
    if !matches!(
        suffix,
        "" | "/" | "/files" | "/files/" | "/commits" | "/commits/"
    ) {
        return None;
    }
    let number = number.parse::<u64>().ok().filter(|n| *n > 0)?;
    Some(Reference { repository, number })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OriginMatch {
    Match,
    Different,
    Unreadable,
}

impl Reference<'_> {
    /// Compare the URL repository with origin, not an environment override.
    pub(crate) fn origin_match(&self, top: &Path) -> OriginMatch {
        self.compare_origin(super::origin(top).as_deref())
    }

    fn compare_origin(&self, origin: Option<&str>) -> OriginMatch {
        match origin.filter(|origin| super::slug_is_whole(origin)) {
            Some(origin) if self.repository.eq_ignore_ascii_case(origin) => OriginMatch::Match,
            Some(_) => OriginMatch::Different,
            None => OriginMatch::Unreadable,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum State {
    Open,
    Closed,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Pull {
    pub state: State,
    pub merged_at: Option<String>,
    pub head_ref: String,
    pub head_sha: String,
    pub head_repository: Option<String>,
}

impl Pull {
    /// A deleted head repository is not a match and must not be fetched from origin.
    pub(crate) fn same_repository(&self, reference: &Reference<'_>) -> bool {
        self.head_repository
            .as_deref()
            .is_some_and(|repo| repo.eq_ignore_ascii_case(reference.repository))
    }
}

/// Read one PR from origin. Reasons are core-owned and never include gh output.
pub(crate) fn read(top: &Path, reference: &Reference<'_>) -> Result<Pull, String> {
    if !super::slug_is_whole(reference.repository) || reference.number == 0 {
        return Err(
            "the pull request reference is invalid; provide a GitHub pull request URL".into(),
        );
    }
    match reference.origin_match(top) {
        OriginMatch::Match => {}
        OriginMatch::Different => {
            return Err(
                "the pull request repository does not match origin; use a pull request from origin"
                    .into(),
            );
        }
        OriginMatch::Unreadable => {
            return Err("origin is unavailable or is not a recognized GitHub repository; check origin and retry".into());
        }
    }
    let deadline = Instant::now() + super::TIMEOUT;
    let explicit = crate::github_token::explicit_gh()?;
    let path = format!("repos/{}/pulls/{}", reference.repository, reference.number);
    let bytes = super::gh_api(top, explicit.as_deref(), &path, deadline)?;
    parse_response(&bytes, reference.number).ok_or_else(|| {
        "gh returned invalid pull request fields; check the pull request and retry".to_string()
    })
}

/// Git branch syntax, including the stricter rules for `git check-ref-format --branch`.
fn branch_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name != "HEAD"
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .bytes()
            .any(|b| b.is_ascii_control() || b" ~^:?*[\\".contains(&b))
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

// GitHub's REST timestamps use UTC, for example 2026-01-01T00:00:00Z.
// Restrict the text before any caller can include it in a refusal.
fn github_timestamp(time: &str) -> bool {
    let bytes = time.as_bytes();
    bytes.len() == 20
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            10 => *b == b'T',
            13 | 16 => *b == b':',
            19 => *b == b'Z',
            _ => b.is_ascii_digit(),
        })
}

fn parse_response(bytes: &[u8], number: u64) -> Option<Pull> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if value.get("number")?.as_u64()? != number {
        return None;
    }
    let state = match value.get("state")?.as_str()? {
        "open" => State::Open,
        "closed" => State::Closed,
        _ => return None,
    };
    let merged_at = match value.get("merged_at")? {
        serde_json::Value::Null => None,
        serde_json::Value::String(time) if github_timestamp(time) => Some(time.clone()),
        _ => return None,
    };
    if state == State::Open && merged_at.is_some() {
        return None;
    }
    let head = value.get("head")?;
    let head_ref = head.get("ref")?.as_str().filter(|s| branch_name(s))?;
    let head_sha = head
        .get("sha")?
        .as_str()
        .filter(|sha| matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let head_repository = match head.get("repo") {
        None | Some(serde_json::Value::Null) => None,
        Some(repo) => Some(
            repo.get("full_name")?
                .as_str()
                .filter(|repo| super::slug_is_whole(repo))?
                .to_string(),
        ),
    };
    Some(Pull {
        state,
        merged_at,
        head_ref: head_ref.to_string(),
        head_sha: head_sha.to_string(),
        head_repository,
    })
}

#[cfg(test)]
mod tests {
    use super::{OriginMatch, Reference, State, parse, parse_response};
    use serde_json::{Value, json};

    #[test]
    fn whole_request_links() {
        for (name, request, expected) in [
            (
                "plain",
                "https://github.com/example/widgets/pull/7",
                Some(("example/widgets", 7)),
            ),
            (
                "whitespace",
                "  https://github.com/Example/Widgets/pull/8/\n",
                Some(("Example/Widgets", 8)),
            ),
            (
                "files",
                "https://github.com/example/widgets/pull/9/files",
                Some(("example/widgets", 9)),
            ),
            (
                "files trailing slash",
                "https://github.com/example/widgets/pull/9/files/",
                Some(("example/widgets", 9)),
            ),
            (
                "commits",
                "https://github.com/example/widgets/pull/10/commits",
                Some(("example/widgets", 10)),
            ),
            (
                "commits trailing slash",
                "https://github.com/example/widgets/pull/10/commits/",
                Some(("example/widgets", 10)),
            ),
            (
                "prose",
                "review https://github.com/example/widgets/pull/7",
                None,
            ),
            (
                "suffix text",
                "https://github.com/example/widgets/pull/7 thanks",
                None,
            ),
            (
                "wrong host",
                "https://github.com.example.test/example/widgets/pull/7",
                None,
            ),
            ("http", "http://github.com/example/widgets/pull/7", None),
            ("issue", "https://github.com/example/widgets/issues/7", None),
            ("zero", "https://github.com/example/widgets/pull/0", None),
            (
                "overflow",
                "https://github.com/example/widgets/pull/18446744073709551616",
                None,
            ),
            (
                "query",
                "https://github.com/example/widgets/pull/7?x=1",
                None,
            ),
            (
                "fragment",
                "https://github.com/example/widgets/pull/7#top",
                None,
            ),
            (
                "extra path",
                "https://github.com/example/widgets/pull/7/files/extra",
                None,
            ),
            (
                "duplicate slash",
                "https://github.com/example/widgets/pull/7//",
                None,
            ),
            (
                "invalid repository",
                "https://github.com/example/../pull/7",
                None,
            ),
        ] {
            assert_eq!(
                parse(request).map(|r| (r.repository, r.number)),
                expected,
                "{name}"
            );
        }
        let reference = Reference {
            repository: "Example/Widgets",
            number: 7,
        };
        for (name, origin, expected) in [
            (
                "same repository",
                Some("example/widgets"),
                OriginMatch::Match,
            ),
            (
                "different repository",
                Some("example/other"),
                OriginMatch::Different,
            ),
            (
                "different owner",
                Some("other/widgets"),
                OriginMatch::Different,
            ),
            ("unavailable", None, OriginMatch::Unreadable),
            (
                "invalid repository",
                Some("example/../extra"),
                OriginMatch::Unreadable,
            ),
        ] {
            assert_eq!(reference.compare_origin(origin), expected, "{name}");
        }
    }

    #[test]
    fn response_requires_safe_fields_and_distinguishes_forks() {
        let sha = "a".repeat(40);
        let base = json!({"number":7, "state":"open", "merged_at":null, "head": {
            "ref":"feature/change", "sha":sha, "repo":{"full_name":"example/widgets"}
        }});
        let reference = Reference {
            repository: "Example/Widgets",
            number: 7,
        };
        for (name, state, merged, repo, expected) in [
            (
                "open same repo",
                "open",
                Value::Null,
                json!({"full_name":"example/widgets"}),
                Some((State::Open, false, true)),
            ),
            (
                "closed",
                "closed",
                Value::Null,
                json!({"full_name":"example/widgets"}),
                Some((State::Closed, false, true)),
            ),
            (
                "merged",
                "closed",
                json!("2026-01-01T00:00:00Z"),
                json!({"full_name":"example/widgets"}),
                Some((State::Closed, true, true)),
            ),
            (
                "fork",
                "open",
                Value::Null,
                json!({"full_name":"other/widgets"}),
                Some((State::Open, false, false)),
            ),
            (
                "deleted",
                "open",
                Value::Null,
                Value::Null,
                Some((State::Open, false, false)),
            ),
            (
                "merged deleted head repo",
                "closed",
                json!("2026-01-01T00:00:00Z"),
                Value::Null,
                Some((State::Closed, true, false)),
            ),
            (
                "unknown state",
                "pending",
                Value::Null,
                json!({"full_name":"example/widgets"}),
                None,
            ),
            (
                "open merged",
                "open",
                json!("2026-01-01T00:00:00Z"),
                json!({"full_name":"example/widgets"}),
                None,
            ),
            (
                "empty merged",
                "closed",
                json!(""),
                json!({"full_name":"example/widgets"}),
                None,
            ),
            (
                "bad repository",
                "open",
                Value::Null,
                json!({"full_name":"../bad"}),
                None,
            ),
        ] {
            let mut value = base.clone();
            value["state"] = json!(state);
            value["merged_at"] = merged;
            value["head"]["repo"] = repo;
            let parsed = parse_response(value.to_string().as_bytes(), reference.number);
            let actual = parsed.map(|p| {
                assert_eq!(p.head_ref, "feature/change", "{name}");
                assert_eq!(p.head_sha, sha, "{name}");
                let same = p.same_repository(&reference);
                (p.state, p.merged_at.is_some(), same)
            });
            assert_eq!(actual, expected, "{name}");
        }
        for (name, section, key, value) in [
            ("missing number", "", "number", None),
            ("different number", "", "number", Some(json!(8))),
            ("string number", "", "number", Some(json!("7"))),
            ("negative number", "", "number", Some(json!(-7))),
            ("missing state", "", "state", None),
            ("missing merged_at", "", "merged_at", None),
            ("missing head", "", "head", None),
            ("missing ref", "head", "ref", None),
            ("missing sha", "head", "sha", None),
            ("bad merged type", "", "merged_at", Some(json!(false))),
            (
                "merged control characters",
                "",
                "merged_at",
                Some(json!("2026-01-01T00:00:00Z\nalert")),
            ),
            (
                "merged escaped display",
                "",
                "merged_at",
                Some(json!("\u{1b}[31m")),
            ),
            (
                "option-like ref",
                "head",
                "ref",
                Some(json!("--upload-pack=bad")),
            ),
            ("ref injection", "head", "ref", Some(json!("x\ny"))),
            ("ref named HEAD", "head", "ref", Some(json!("HEAD"))),
            ("ref traversal", "head", "ref", Some(json!("a/../b"))),
            ("ref backslash", "head", "ref", Some(json!("a\\b"))),
            ("ref empty component", "head", "ref", Some(json!("a//b"))),
            ("ref trailing slash", "head", "ref", Some(json!("a/"))),
            ("ref hidden component", "head", "ref", Some(json!("a/.b"))),
            (
                "ref lock component",
                "head",
                "ref",
                Some(json!("a/b.lock/c")),
            ),
            ("ref revision syntax", "head", "ref", Some(json!("a@{1}"))),
            ("short sha", "head", "sha", Some(json!("abc"))),
            ("invalid sha", "head", "sha", Some(json!("z".repeat(40)))),
            ("missing repo name", "head", "repo", Some(json!({}))),
        ] {
            let mut candidate = base.clone();
            let object = if section.is_empty() {
                &mut candidate
            } else {
                &mut candidate[section]
            };
            if let Some(value) = value {
                object[key] = value;
            } else {
                object.as_object_mut().unwrap().remove(key);
            }
            assert!(
                parse_response(candidate.to_string().as_bytes(), reference.number).is_none(),
                "{name}"
            );
        }
        let mut sha256 = base.clone();
        sha256["head"]["sha"] = json!("a".repeat(64));
        assert_eq!(
            parse_response(sha256.to_string().as_bytes(), reference.number)
                .unwrap()
                .head_sha
                .len(),
            64
        );
        let mut missing_repo = base.clone();
        missing_repo["state"] = json!("closed");
        missing_repo["merged_at"] = json!("2026-01-01T00:00:00Z");
        missing_repo["head"].as_object_mut().unwrap().remove("repo");
        let merged = parse_response(missing_repo.to_string().as_bytes(), reference.number).unwrap();
        assert!(merged.merged_at.is_some());
        assert!(!merged.same_repository(&reference));
        assert!(parse_response(b"not json", reference.number).is_none());
    }
}
