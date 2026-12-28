//! Test data files: data that tests read, such as conformance vectors. The same config also
//! names the repository's own test file globs in `test.files` (contract §6, "Repository test
//! files").
//!
//! The repository config lists them in `test.dataFiles`. `test-first` may write them, they
//! freeze with the tests, and the guard, mutation and the gate treat them as test files
//! (contract §6, "Test data files"). The globs come only from the config at the run base,
//! or at the pull request base for the gate. Two layers keep them away from code:
//!
//! - [`check_glob`] refuses a glob that could match code, a script, build config or a
//!   dot folder, so the guard's `mayWrite` list stays safe without exclusions.
//! - [`TestData::covers`] also refuses each path that a pack owns, that is a trust root or
//!   a protected config path, or that a package manager reads.

use crate::PackError;
use crate::manifest::Pack;
use adlc_signals::{Diff, FileChange, Status};
use serde_json::Value;
use std::path::Path;

/// The config key, for messages.
pub const KEY: &str = "test.dataFiles";
/// The config key of the repository's own test file globs, for messages.
pub const TESTS_KEY: &str = "test.files";
/// The most globs that `test.dataFiles` may hold.
pub const MAX_GLOBS: usize = 32;
/// The longest glob, in bytes.
const MAX_GLOB_LEN: usize = 256;

/// The extensions that a data glob may end with: plain data that no build tool, shell or
/// interpreter runs. Every other extension is refused, so a new code or config type never
/// becomes writable by accident.
pub const DATA_EXTENSIONS: &[&str] = &[
    "jsonl", "ndjson", "csv", "tsv", "psv", "txt", "snap", "golden", "expected", "out", "dat",
    "bin",
];

/// File name globs, in folded case, that build tools and package managers read even with a
/// data extension. A data glob that can match one is refused, and so is a path with one.
const REFUSED_NAMES: &[&str] = &[
    "cmakelists.txt",
    "requirements*.txt",
    "constraints*.txt",
    "*requirements.txt",
    "pipfile*",
    "robots.txt",
    "llms.txt",
    "llms-full.txt",
    "bun.lockb",
];

/// The test data globs of one config, and the rules that keep them off protected paths.
#[derive(Debug, Clone, Default)]
pub struct TestData {
    globs: Vec<String>,
    rules: adlc_signals::RepoRules,
    /// The globs of `test.files`: test files of a language pack that its own `testFiles`
    /// globs do not name, such as `**/*_test.ts`.
    tests: Vec<String>,
}

impl TestData {
    /// No test data: the state for a run without a base config, or with an unreadable one.
    pub fn none() -> Self {
        Self::default()
    }

    /// Reads and checks `test.dataFiles` from config text. A missing config, `test`
    /// section or key gives no test data. A wrong value refuses.
    pub fn from_config(text: Option<&str>) -> Result<Self, PackError> {
        let Some(text) = text else {
            return Ok(Self::none());
        };
        let value: Value = serde_json::from_str(text).map_err(|e| {
            error(
                format!("Invalid JSON: {e}."),
                "Fix .adlc/config.json, then call done.",
            )
        })?;
        let tests = test_files(&value)?;
        let Some(list) = value.get("test").and_then(|test| test.get("dataFiles")) else {
            return Ok(Self {
                tests,
                ..Self::none()
            });
        };
        let next = format!(
            "Set {KEY} to a list of at most {MAX_GLOBS} globs such as `conformance/vectors/**/*.jsonl`, then call done."
        );
        let list = list
            .as_array()
            .ok_or_else(|| error(format!("{KEY} must be a list of globs."), &next))?;
        if list.len() > MAX_GLOBS {
            return Err(error(
                format!(
                    "{KEY} holds {} globs; the limit is {MAX_GLOBS}.",
                    list.len()
                ),
                &next,
            ));
        }
        let mut globs = Vec::new();
        for (index, glob) in list.iter().enumerate() {
            let glob = glob
                .as_str()
                .ok_or_else(|| error(format!("{KEY}[{index}] must be a string."), &next))?;
            check_glob(glob).map_err(|reason| {
                error(
                    format!("{KEY}[{index}] `{glob}` {reason}"),
                    "Write each glob under a named folder and end it with a data file extension, such as `conformance/vectors/**/*.jsonl`, then call done.",
                )
            })?;
            globs.push(glob.to_owned());
        }
        let rules = adlc_signals::RepoRules::from_config_json(Some(text))
            .map_err(|e| error(e.message, "Fix .adlc/config.json, then call done."))?;
        Ok(Self {
            globs,
            rules,
            tests,
        })
    }

    /// The test data of the config at the commit `base`. A base without the config gives
    /// no test data.
    pub fn at_base(top: &Path, base: &str) -> Result<Self, PackError> {
        let text =
            crate::team_rules::base_text(top, base, ".adlc/config.json").map_err(|message| {
                PackError::new(
                    message,
                    "Check that the run base commit is in the repository, then call done again.",
                )
            })?;
        Self::from_config(text.as_deref())
    }

    /// The test data of the run's base config. Without a readable base, or with a config
    /// that the checks refuse, there is no test data, so nothing more is writable.
    pub fn of_run(top: &Path, run_dir: &Path) -> Self {
        crate::changes::base(run_dir)
            .and_then(|base| Self::at_base(top, &base))
            .unwrap_or_default()
    }

    /// The globs, as the config lists them.
    pub fn globs(&self) -> &[String] {
        &self.globs
    }

    /// The globs of `test.files`, as the config lists them.
    pub fn test_globs(&self) -> &[String] {
        &self.tests
    }

    /// Whether `path` is a test file by `test.files`: a glob matches it, and a language pack
    /// owns it.
    pub fn is_test(&self, path: &str) -> bool {
        adlc_paths::glob::any_match(&self.tests, path) && packs().iter().any(|pack| pack.owns(path))
    }

    /// `packs` with the globs of `test.files` among the test files of each pack that owns the
    /// files they name. Without such globs, `packs` as they are.
    pub fn with_tests<'a>(&self, packs: &'a [Pack]) -> std::borrow::Cow<'a, [Pack]> {
        if self.tests.is_empty() {
            std::borrow::Cow::Borrowed(packs)
        } else {
            std::borrow::Cow::Owned(crate::manifest::with_test_files(packs, &self.tests))
        }
    }

    /// Whether a glob matches `path`, whether or not the path is allowed.
    pub fn matches(&self, path: &str) -> bool {
        adlc_paths::glob::any_match(&self.globs, path)
    }

    /// Whether `path` is a test data file: a glob matches it and no rule refuses it.
    pub fn covers(&self, path: &str) -> bool {
        self.matches(path) && refused(path, &self.rules).is_none()
    }

    /// The paths among `paths` that a glob matches but a rule refuses, each with the reason.
    pub fn refused<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(&'a str, &'static str)> {
        paths
            .into_iter()
            .filter(|path| self.matches(path))
            .filter_map(|path| refused(path, &self.rules).map(|reason| (path, reason)))
            .collect()
    }
}

/// The most globs that `test.files` may hold.
pub const MAX_TEST_GLOBS: usize = 16;

/// Reads and checks `test.files` of the config `value`. A missing key gives no globs.
fn test_files(value: &Value) -> Result<Vec<String>, PackError> {
    let Some(list) = value.get("test").and_then(|test| test.get("files")) else {
        return Ok(Vec::new());
    };
    let next = format!(
        "Set {TESTS_KEY} to a list of at most {MAX_TEST_GLOBS} globs such as `**/*_test.ts`, then call done."
    );
    let list = list
        .as_array()
        .ok_or_else(|| error(format!("{TESTS_KEY} must be a list of globs."), &next))?;
    if list.len() > MAX_TEST_GLOBS {
        return Err(error(
            format!(
                "{TESTS_KEY} holds {} globs; the limit is {MAX_TEST_GLOBS}.",
                list.len()
            ),
            &next,
        ));
    }
    let mut globs = Vec::new();
    for (index, glob) in list.iter().enumerate() {
        let glob = glob
            .as_str()
            .ok_or_else(|| error(format!("{TESTS_KEY}[{index}] must be a string."), &next))?;
        check_test_glob(glob).map_err(|reason| {
            error(
                format!("{TESTS_KEY}[{index}] `{glob}` {reason}"),
                "Write each glob as a file name with a test word and the extension of a language pack, such as `**/*_test.ts`, then call done.",
            )
        })?;
        globs.push(glob.to_owned());
    }
    Ok(globs)
}

/// Checks one `test.files` glob. The error is the rest of a sentence that starts with the glob.
pub fn check_test_glob(glob: &str) -> Result<(), String> {
    if glob.is_empty() || glob.len() > MAX_GLOB_LEN {
        return Err(format!("must hold 1 to {MAX_GLOB_LEN} bytes."));
    }
    if glob
        .chars()
        .any(|c| c.is_control() || c == '\\' || c == ':')
    {
        return Err("must use `/` separators and no control character, `\\` or `:`.".into());
    }
    let parts: Vec<&str> = glob.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == ".." || part.starts_with('.'))
    {
        return Err(
            "must be a relative path with no empty part and no part that starts with `.`.".into(),
        );
    }
    let name = parts[parts.len() - 1];
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return Err("must end with a file extension such as `*_test.ts`.".into());
    };
    if extension.is_empty()
        || !extension
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err("must end with a literal file extension such as `*_test.ts`.".into());
    }
    // A name of only wildcards would make every source file of the pack a test.
    if !stem.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err(
            "must name a test word in the file name, such as `*_test.ts`, not only `*`.".into(),
        );
    }
    if !packs()
        .iter()
        .any(|pack| pack.owns(&format!("x.{extension}")))
    {
        return Err(format!(
            "ends with `.{extension}`, which no language pack owns."
        ));
    }
    Ok(())
}

fn error(message: String, next: &str) -> PackError {
    PackError::new(format!(".adlc/config.json: {message}"), next)
}

/// Checks one `test.dataFiles` glob. The error is the rest of a sentence that starts with
/// the glob.
pub fn check_glob(glob: &str) -> Result<(), String> {
    if glob.is_empty() || glob.len() > MAX_GLOB_LEN {
        return Err(format!("must hold 1 to {MAX_GLOB_LEN} bytes."));
    }
    if glob
        .chars()
        .any(|c| c.is_control() || c == '\\' || c == ':')
    {
        return Err("must use `/` separators and no control character, `\\` or `:`.".into());
    }
    let parts: Vec<&str> = glob.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return Err("must be a relative path with no empty, `.` or `..` part.".into());
    }
    let first = parts[0];
    if first.contains('*') || first.starts_with('.') {
        return Err("must start with a named folder that does not start with `.`.".into());
    }
    if parts.len() < 2 {
        return Err("must name a file inside a folder.".into());
    }
    if parts.iter().any(|part| part.starts_with('.')) {
        return Err("must not name a part that starts with `.`.".into());
    }
    let name = parts[parts.len() - 1];
    if name.contains("**") {
        return Err("must end with a file name such as `*.jsonl`, not `**`.".into());
    }
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return Err("must end with a file extension such as `*.jsonl`.".into());
    };
    if stem.is_empty()
        || extension.is_empty()
        || !extension
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err("must end with a literal file extension such as `*.jsonl`.".into());
    }
    if let Some(reason) = refused_extension(extension) {
        return Err(format!("ends with `.{extension}`, {reason}."));
    }
    let folded = name.to_ascii_lowercase();
    if let Some(root) =
        adlc_signals::trust_root_names().find(|root| adlc_paths::glob::matches(&folded, root))
    {
        return Err(format!(
            "can match `{root}`, a trust-root file name. Use a narrower name, such as `*.jsonl`."
        ));
    }
    if let Some(refused) = refused_name(name) {
        return Err(format!(
            "can match `{refused}`, which a build tool or package manager reads. Use a narrower name."
        ));
    }
    Ok(())
}

/// Why a data glob or path may not end with `extension`, if it may not.
fn refused_extension(extension: &str) -> Option<&'static str> {
    let extension = extension.to_ascii_lowercase();
    if !DATA_EXTENSIONS.contains(&extension.as_str()) {
        return Some("which is not a plain data extension");
    }
    if packs()
        .iter()
        .any(|pack| owned(pack, &format!("x.{extension}")))
    {
        return Some("which a language pack owns");
    }
    None
}

/// The refused file name that the folded name glob or name `name` can match, if any.
fn refused_name(name: &str) -> Option<&'static str> {
    let folded = name.to_ascii_lowercase();
    // A glob name can match a refused name when it matches one of its samples: the name
    // with each `*` left out, or filled with `-dev`.
    REFUSED_NAMES.iter().copied().find(|refused| {
        adlc_paths::glob::matches(refused, &folded)
            || [refused.replace('*', ""), refused.replace('*', "-dev")]
                .iter()
                .any(|sample| adlc_paths::glob::matches(&folded, sample))
    })
}

fn packs() -> &'static [Pack] {
    crate::manifest::builtin().unwrap_or(&[])
}

fn owned(pack: &Pack, path: &str) -> bool {
    pack.owns(path) || pack.is_test(path) || pack.has_test_modules(path)
}

/// Why `path` cannot be test data, if it cannot.
fn refused(path: &str, rules: &adlc_signals::RepoRules) -> Option<&'static str> {
    if crate::manifest::builtin().is_err() {
        return Some("the language packs cannot be read");
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || part.starts_with('.') || part.contains(['\\', ':']))
    {
        return Some("a part of the path starts with `.` or is not a plain name");
    }
    let name = parts[parts.len() - 1].to_ascii_lowercase();
    let windows = name.trim_end_matches(['.', ' ']);
    match windows.rsplit_once('.') {
        Some((_, extension)) if refused_extension(extension).is_none() => {}
        _ => return Some("its extension is code, a script or build config"),
    }
    if refused_name(windows).is_some() {
        return Some("a package manager or build tool reads it");
    }
    if packs().iter().any(|pack| owned(pack, path)) {
        return Some("a language pack owns it");
    }
    if adlc_signals::protected_path(path, rules) {
        return Some("it is a trust-root or protected path");
    }
    None
}

/// Whether `path` is a pack test file, a test file by `test.files`, or covered test data.
pub fn is_test_or_data(packs: &[Pack], data: &TestData, path: &str) -> bool {
    packs.iter().any(|pack| pack.is_test(path)) || data.is_test(path) || data.covers(path)
}

/// Whether `diff` changes a test: a pack test file, a test file by `test.files` or covered test
/// data that the diff does not delete, or a file whose inline test modules changed. The code
/// around the modules may change too (contract §6, "Test-first: off").
pub fn changes_a_test(diff: &Diff, packs: &[Pack], data: &TestData) -> bool {
    // A diff without rename detection shows a move as a deleted and an added file. An added
    // file with the bytes of a deleted one is that move, not a changed test.
    let deleted: std::collections::HashSet<&str> = diff
        .files
        .iter()
        .filter(|file| file.status == Status::Deleted)
        .filter_map(|file| file.old.as_deref())
        .collect();
    diff.files.iter().any(|file| {
        file.status != Status::Deleted
            && !file.same_bytes
            && !file.symlink_changed
            && !file.new_link
            && !file.new.as_deref().is_some_and(|new| deleted.contains(new))
            && ((is_test_or_data(packs, data, &file.path) && adds_content(file))
                || crate::test_modules::modules_changed(
                    &file.path,
                    file.old.as_deref().map(str::as_bytes),
                    file.new.as_deref().map(str::as_bytes),
                ))
    })
}

/// Whether a change to a file adds content: a line that the old side does not have, or new
/// bytes in a binary file. A pure move or a change that only removes lines adds none.
fn adds_content(file: &FileChange) -> bool {
    if file.binary {
        return !file.same_bytes;
    }
    let Some(new) = file.new.as_deref() else {
        return false;
    };
    let old: std::collections::HashSet<&str> =
        file.old.as_deref().unwrap_or_default().lines().collect();
    new.lines()
        .any(|line| !line.trim().is_empty() && !old.contains(line))
}

/// The diff with the test data of the run base dropped and the inline test module lines
/// removed from both sides of each file that a `testModules` rule covers.
///
/// A file keeps its path and module. When either side of a file cannot be parsed, the whole
/// file stays, so every changed line counts.
pub fn counted_diff(diff: &Diff, data: &TestData) -> Diff {
    let mut counted = diff.clone();
    counted.files.retain(|file| !data.covers(&file.path));
    for file in &mut counted.files {
        let before_changed = file.old != file.new;
        strip_test_modules(file);
        if before_changed && file.old == file.new && file.status.renamed_from().is_some() {
            // A move whose only edit is in its test modules still counts as one changed file
            // with no changed lines.
            file.status = Status::Modified;
        }
    }
    counted
}

/// Remove the test module spans from both sides of `file`. Leave both sides whole when either
/// side cannot be parsed or a rule does not cover the path.
fn strip_test_modules(file: &mut FileChange) {
    if crate::test_modules::rule_for(&file.path).is_none() {
        return;
    }
    let strip = |text: &str| -> Result<String, ()> {
        match crate::test_modules::find(&file.path, text.as_bytes()) {
            Some(crate::test_modules::Modules::Parsed { spans, .. }) => {
                let bytes = text.as_bytes();
                let mut outside = Vec::with_capacity(bytes.len());
                let mut at = 0;
                for span in spans {
                    outside.extend_from_slice(&bytes[at..span.start]);
                    at = span.end;
                }
                outside.extend_from_slice(&bytes[at..]);
                String::from_utf8(outside).map_err(|_| ())
            }
            Some(crate::test_modules::Modules::Unparsed(_)) => Err(()),
            None => Ok(text.to_owned()),
        }
    };
    let old = match file.old.as_deref().map(strip) {
        Some(Ok(text)) => Some(text),
        Some(Err(())) => return,
        None => None,
    };
    let new = match file.new.as_deref().map(strip) {
        Some(Ok(text)) => Some(text),
        Some(Err(())) => return,
        None => None,
    };
    file.old = old;
    file.new = new;
}
