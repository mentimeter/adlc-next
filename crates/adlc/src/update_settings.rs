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

/// The wait after a release's publish time, in hours, without `waitHours`.
pub(crate) const DEFAULT_WAIT_HOURS: u32 = 2;

/// The longest wait that `waitHours` can set, in hours.
const MAX_WAIT_HOURS: u64 = 72;

/// What `.adlc/updates.json` sets. Every key is optional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpdateSettings {
    /// `auto`: `Some(true)` for `on`, `Some(false)` for `off`, `None` when the file does not set
    /// it. Without it, automatic updates are off.
    pub auto: Option<bool>,
    /// `lock`: the repository's `auto` wins over a person's `update.auto`.
    pub lock: bool,
    /// `waitHours`: how long a new release waits after its publish time, from 0 to 72.
    pub wait_hours: u32,
    /// The one extra advisories file, besides the public one.
    pub advisories: Option<Source>,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            auto: None,
            lock: false,
            wait_hours: DEFAULT_WAIT_HOURS,
            advisories: None,
        }
    }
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
        Self {
            auto: match value["auto"].as_str() {
                Some("on") => Some(true),
                Some("off") => Some(false),
                _ => None,
            },
            lock: value["lock"].as_bool().unwrap_or(false),
            wait_hours: value["waitHours"]
                .as_u64()
                .filter(|hours| *hours <= MAX_WAIT_HOURS)
                .and_then(|hours| u32::try_from(hours).ok())
                .unwrap_or(DEFAULT_WAIT_HOURS),
            advisories,
        }
    }

    /// Whether automatic updates are on: a person's `update.auto` wins over the repository's
    /// `auto`, unless the repository sets `lock`. Without either, they are off.
    pub(crate) fn auto_on(&self, personal: Option<bool>) -> bool {
        if self.lock {
            return self.auto.unwrap_or(false);
        }
        personal.or(self.auto).unwrap_or(false)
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

    #[test]
    fn auto_wait_and_lock_read_leniently() {
        // (name, file, auto, lock, waitHours)
        let rows = [
            ("no keys", json!({}), None, false, 2),
            ("on", json!({"auto": "on"}), Some(true), false, 2),
            (
                "off",
                json!({"auto": "off", "lock": true}),
                Some(false),
                true,
                2,
            ),
            (
                "other auto value",
                json!({"auto": true, "lock": "yes"}),
                None,
                false,
                2,
            ),
            ("no wait", json!({"waitHours": 0}), None, false, 0),
            ("longest wait", json!({"waitHours": 72}), None, false, 72),
            ("too long a wait", json!({"waitHours": 73}), None, false, 2),
            ("a negative wait", json!({"waitHours": -1}), None, false, 2),
            (
                "a wait with a fraction",
                json!({"waitHours": 1.5}),
                None,
                false,
                2,
            ),
        ];
        for (name, file, auto, lock, wait) in rows {
            let settings = UpdateSettings::parse(file.to_string().as_bytes());
            assert_eq!(
                (settings.auto, settings.lock, settings.wait_hours),
                (auto, lock, wait),
                "{name}"
            );
        }
    }

    #[test]
    fn the_file_comes_from_a_commit_or_the_default_branch() {
        let scratch = crate::testutil::temp_repo("update-settings-commits");
        let top: &Path = &scratch;
        let git = |args: &[&str]| crate::testutil::git(top, args).unwrap();
        let commit = |auto: Option<&str>| {
            std::fs::create_dir_all(top.join(".adlc")).unwrap();
            match auto {
                Some(auto) => std::fs::write(
                    top.join(PATH),
                    json!({"schema": SCHEMA, "auto": auto}).to_string(),
                )
                .unwrap(),
                None => {
                    let _ = std::fs::remove_file(top.join(PATH));
                }
            }
            git(&["add", "-A"]);
            git(&["commit", "--allow-empty", "-q", "-m", "settings"]);
            git(&["rev-parse", "HEAD"]).trim().to_owned()
        };
        let none = commit(None);
        let off = commit(Some("off"));
        git(&["update-ref", "refs/remotes/origin/main", &off]);
        commit(Some("on"));
        // (name, auto)
        let rows = [
            (
                "a commit without the file",
                UpdateSettings::at(top, &none).auto,
                None,
            ),
            (
                "a commit with the file",
                UpdateSettings::at(top, &off).auto,
                Some(false),
            ),
            ("HEAD", UpdateSettings::at(top, "HEAD").auto, Some(true)),
            (
                "doctor reads the default branch",
                UpdateSettings::for_doctor(top).auto,
                Some(false),
            ),
        ];
        for (name, auto, expected) in rows {
            assert_eq!(auto, expected, "{name}");
        }
        git(&["update-ref", "-d", "refs/remotes/origin/main"]);
        assert_eq!(
            UpdateSettings::for_doctor(top).auto,
            Some(true),
            "doctor reads HEAD without a default branch"
        );
    }

    #[test]
    fn a_person_wins_unless_the_repository_locks() {
        // (name, repository auto, lock, personal update.auto, on)
        let rows = [
            ("off by default", None, false, None, false),
            ("repository on", Some(true), false, None, true),
            ("personal on", None, false, Some(true), true),
            ("personal off wins", Some(true), false, Some(false), false),
            ("locked on", Some(true), true, Some(false), true),
            ("locked off", Some(false), true, Some(true), false),
            ("locked without auto", None, true, Some(true), false),
        ];
        for (name, auto, lock, personal, on) in rows {
            let settings = UpdateSettings {
                auto,
                lock,
                ..UpdateSettings::default()
            };
            assert_eq!(settings.auto_on(personal), on, "{name}");
        }
    }
}
