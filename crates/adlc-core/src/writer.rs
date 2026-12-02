//! The core build that last saved a run (contract §13, "The run's writer").
//!
//! Each save of `state.json` records the core version and build. A core older
//! than that writer refuses the run, so it never continues a run that a newer
//! core shaped.

use crate::refusal::Refusal;
use serde_json::{Value, json};
use std::cmp::Ordering;

/// The `writer` field of `state.json`.
pub const FIELD: &str = "writer";

/// A core build, as `state.json` records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Writer {
    /// The core version, such as `0.1.0-alpha.6`.
    pub version: String,
    /// The build identity: the version plus the build commit, or plus a
    /// fingerprint of the binary when the build has no commit.
    pub build: String,
    /// The build commit time in Unix seconds, for a branch build.
    pub commit_time: Option<i64>,
}

impl Writer {
    /// This binary.
    pub fn current() -> Self {
        Self {
            version: crate::version().into(),
            build: adlc_packs::binary_version().into(),
            commit_time: crate::build_info::Build::current().and_then(|build| build.time),
        }
    }

    pub fn json(&self) -> Value {
        let mut value = json!({"version": self.version, "build": self.build});
        if let Some(time) = self.commit_time {
            value["commitTime"] = json!(time);
        }
        value
    }

    /// Reads a `writer` value. `None` when it has not the expected shape.
    pub fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "version" | "build" | "commitTime"))
        {
            return None;
        }
        Some(Self {
            version: object.get("version")?.as_str()?.into(),
            build: object.get("build")?.as_str()?.into(),
            commit_time: match object.get("commitTime") {
                None => None,
                Some(time) => Some(time.as_i64()?),
            },
        })
    }

    /// Whether `self` is a newer build than `own`. A newer version is newer.
    /// With the same version, a later commit time is newer when both builds
    /// have one. Anything else cannot be ordered and is not newer.
    fn newer_than(&self, own: &Self) -> bool {
        match compare_versions(&self.version, &own.version) {
            Some(Ordering::Greater) => true,
            Some(Ordering::Equal) => self
                .commit_time
                .zip(own.commit_time)
                .is_some_and(|(saved, own)| saved > own),
            _ => false,
        }
    }
}

/// The saved `state.json` at `path` as JSON, for the writer check. Only a
/// regular file is read: the check never blocks on a pipe or follows a link.
/// Anything else reads as no saved state, and the state load reports it.
pub(crate) fn saved_state(path: &std::path::Path) -> Option<Value> {
    if !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// Refuses a run whose `state.json` a newer core saved. `state` is the whole
/// state file. A state without `writer` comes from a core before the field
/// existed and is accepted.
pub fn check(state: &Value, run: &str, own: &Writer) -> Result<(), Refusal> {
    let Some(saved) = state.get(FIELD) else {
        return Ok(());
    };
    let Some(saved) = Writer::from_json(saved) else {
        return Err(Refusal::new(
            "state-unreadable",
            format!("The state of run {run} has a `writer` field that is not a core build."),
            "Do not edit the file by hand. Ask the owner to move the run folder outside the runs folder, then call start <request> again.",
        ));
    };
    if !saved.newer_than(own) {
        return Ok(());
    }
    let wanted = if saved.version == own.version {
        &saved.build
    } else {
        &saved.version
    };
    Err(Refusal::new(
        "core-too-old",
        format!(
            "Run {run} was last saved by adlc-next {}, which is newer than this adlc-next {}.",
            saved.build, own.build
        ),
        format!(
            "Update adlc-next to ≥ {wanted}, then repeat the request. Do not continue the run with this older adlc-next."
        ),
    ))
}

/// Semantic version precedence: `MAJOR.MINOR.PATCH`, an optional pre-release
/// after `-`, and build metadata after `+`, which does not count. `None` when
/// either version has another shape.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    let (a, b) = (parse(a)?, parse(b)?);
    Some(a.0.cmp(&b.0).then_with(|| compare_pre(&a.1, &b.1)))
}

type Parsed<'a> = ([u64; 3], Vec<&'a str>);

fn parse(version: &str) -> Option<Parsed<'_>> {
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
        *slot = numeric(numbers.next()?)?;
    }
    numbers.next().is_none().then_some((out, pre))
}

fn numeric(part: &str) -> Option<u64> {
    (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| part.parse().ok())
        .flatten()
}

/// A release outranks any pre-release of the same version. Numeric parts
/// compare as numbers and rank below text parts. More parts rank higher when
/// the shared parts are equal.
fn compare_pre(a: &[&str], b: &[&str]) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    for (x, y) in a.iter().zip(b) {
        let order = match (numeric(x), numeric(y)) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer(version: &str, build: &str, commit_time: Option<i64>) -> Writer {
        Writer {
            version: version.into(),
            build: build.into(),
            commit_time,
        }
    }

    #[test]
    fn versions_follow_semantic_precedence() {
        use Ordering::*;
        for (a, b, order) in [
            ("0.1.0-alpha.6", "0.1.0-alpha.6", Equal),
            ("0.1.0-alpha.7", "0.1.0-alpha.6", Greater),
            ("0.1.0-alpha.10", "0.1.0-alpha.9", Greater),
            ("0.1.0", "0.1.0-alpha.9", Greater),
            ("0.1.0-beta.1", "0.1.0-alpha.9", Greater),
            ("0.1.0-alpha", "0.1.0-alpha.1", Less),
            ("0.2.0-alpha.1", "0.1.9", Greater),
            ("1.0.0+commit.abc", "1.0.0+commit.def", Equal),
        ] {
            assert_eq!(compare_versions(a, b), Some(order), "{a} vs {b}");
        }
        for bad in ["", "1.0", "1.0.0.0", "1.x.0", "1.0.0-", "1.0.0-a..b"] {
            assert_eq!(compare_versions(bad, "1.0.0"), None, "{bad}");
        }
    }

    #[test]
    fn a_state_without_a_writer_is_accepted() {
        let own = writer("0.1.0-alpha.6", "0.1.0-alpha.6+commit.a", None);
        assert!(check(&json!({"run": "T-1"}), "T-1", &own).is_ok());
    }

    #[test]
    fn the_same_or_an_older_writer_is_accepted() {
        let own = writer("0.1.0-alpha.6", "0.1.0-alpha.6+commit.b", Some(200));
        for saved in [
            writer("0.1.0-alpha.6", "0.1.0-alpha.6+commit.b", Some(200)),
            writer("0.1.0-alpha.5", "0.1.0-alpha.5+commit.z", Some(900)),
            writer("0.1.0-alpha.6", "0.1.0-alpha.6+commit.a", Some(100)),
            // Builds without a commit time cannot be ordered.
            writer("0.1.0-alpha.6", "0.1.0-alpha.6+binary.f", None),
        ] {
            let state = json!({ FIELD: saved.json() });
            assert!(check(&state, "T-1", &own).is_ok(), "{saved:?}");
        }
    }

    #[test]
    fn a_newer_version_refuses_and_names_the_version_to_update_to() {
        let own = writer("0.1.0-alpha.6", "0.1.0-alpha.6+commit.b", None);
        let saved = writer("0.1.0-alpha.7", "0.1.0-alpha.7+commit.c", None);
        let refusal = check(&json!({ FIELD: saved.json() }), "T-1", &own).unwrap_err();
        assert_eq!(refusal.code, "core-too-old");
        assert!(
            refusal.message.contains("0.1.0-alpha.7+commit.c"),
            "{}",
            refusal.message
        );
        assert!(
            refusal
                .next
                .starts_with("Update adlc-next to ≥ 0.1.0-alpha.7,"),
            "{}",
            refusal.next
        );
    }

    #[test]
    fn a_later_build_of_the_same_version_refuses_and_names_the_build() {
        let own = writer("0.1.0-alpha.6", "0.1.0-alpha.6+commit.b", Some(100));
        let saved = writer("0.1.0-alpha.6", "0.1.0-alpha.6+commit.c", Some(200));
        let refusal = check(&json!({ FIELD: saved.json() }), "T-1", &own).unwrap_err();
        assert_eq!(refusal.code, "core-too-old");
        assert!(
            refusal
                .next
                .starts_with("Update adlc-next to ≥ 0.1.0-alpha.6+commit.c,"),
            "{}",
            refusal.next
        );
    }

    #[test]
    fn a_malformed_writer_is_unreadable() {
        let own = Writer::current();
        for bad in [
            json!("0.1.0"),
            json!({"version": "0.1.0"}),
            json!({"version": "0.1.0", "build": "x", "extra": 1}),
            json!({"version": "0.1.0", "build": "x", "commitTime": "soon"}),
        ] {
            let refusal = check(&json!({ FIELD: bad }), "T-1", &own).unwrap_err();
            assert_eq!(refusal.code, "state-unreadable", "{bad}");
        }
    }

    #[test]
    fn the_current_writer_names_this_build() {
        let own = Writer::current();
        assert_eq!(own.version, crate::version());
        assert!(own.build.starts_with(crate::version()), "{}", own.build);
        assert_eq!(Writer::from_json(&own.json()), Some(own));
    }
}
