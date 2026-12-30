//! The repository's update settings file, `.adlc/updates.json` (contract §7.1, "Update
//! settings"). It is a separate file on purpose: older cores never read it, so a repository can
//! add it before every person has a core that knows it. The reader is lenient: it ignores
//! unknown keys and each value that it cannot read.

use crate::release_advisories::Source;
use serde_json::Value;
use std::path::Path;

/// The schema of the update settings file.
pub(crate) const SCHEMA: &str = "adlc.updates/1";

/// The path of the file in a repository.
pub(crate) const PATH: &str = ".adlc/updates.json";

/// The largest file that ADLC reads, in bytes.
const MAX_BYTES: usize = 64 * 1024;

/// What `.adlc/updates.json` sets. Every key is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UpdateSettings {
    /// The one extra advisories file, besides the public one.
    pub advisories: Option<Source>,
}

impl UpdateSettings {
    /// Read the file's bytes. A file that is not a JSON object, or that has another schema,
    /// sets nothing.
    pub(crate) fn parse(bytes: &[u8]) -> Self {
        if bytes.len() > MAX_BYTES {
            return Self::default();
        }
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            return Self::default();
        };
        if !value.is_object()
            || value
                .get("schema")
                .is_some_and(|schema| schema.as_str() != Some(SCHEMA))
        {
            return Self::default();
        }
        let advisories = value["advisories"]["repository"]
            .as_str()
            .zip(value["advisories"]["path"].as_str())
            .and_then(|(repository, path)| Source::named(repository, path));
        Self { advisories }
    }

    /// The file as committed at `commit`. A missing or unreadable file sets nothing.
    pub(crate) fn at(top: &Path, commit: &str) -> Self {
        crate::git::git(top, &["cat-file", "blob", &format!("{commit}:{PATH}")])
            .map(|text| Self::parse(text.as_bytes()))
            .unwrap_or_default()
    }

    /// The file at a run's base, as `start` reads it.
    pub(crate) fn at_run_base(repo: &crate::git::Repo, st: &crate::state::RunState) -> Self {
        crate::signals::trusted_run_base(repo, st)
            .ok()
            .flatten()
            .map(|base| Self::at(&repo.top, &base))
            .unwrap_or_default()
    }

    /// The file as doctor reads it: from the default branch, or from `HEAD` when the repository
    /// has no default branch.
    pub(crate) fn for_doctor(top: &Path) -> Self {
        let reference = match adlc_evidence::default_base(top) {
            Ok(adlc_evidence::DefaultBase::Found(reference)) => reference,
            _ => "HEAD",
        };
        Self::at(top, reference)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_reader_ignores_what_it_cannot_read() {
        let extra = Source::named("example-org/example-private", "advisories/advisories.json");
        // (name, file, extra advisories source)
        let rows = [
            ("empty object", json!({}).to_string(), None),
            (
                "advisories",
                json!({"schema": SCHEMA, "advisories": {"repository": "example-org/example-private", "path": "advisories/advisories.json"}}).to_string(),
                extra.clone(),
            ),
            (
                "unknown keys",
                json!({"later": true, "advisories": {"repository": "example-org/example-private", "path": "advisories/advisories.json", "ref": "x"}}).to_string(),
                extra,
            ),
            (
                "a path that leaves the repository",
                json!({"advisories": {"repository": "example-org/example-private", "path": "../x.json"}}).to_string(),
                None,
            ),
            (
                "another schema",
                json!({"schema": "adlc.updates/2", "advisories": {"repository": "example-org/example-private", "path": "a.json"}}).to_string(),
                None,
            ),
            ("not JSON", "{".to_owned(), None),
            ("not an object", "[]".to_owned(), None),
        ];
        for (name, text, advisories) in rows {
            assert_eq!(
                UpdateSettings::parse(text.as_bytes()).advisories,
                advisories,
                "{name}"
            );
        }
    }
}
