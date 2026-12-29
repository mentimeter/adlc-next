//! Repository commands; other settings have other readers.
use crate::PackError;
use crate::command::GitConfig;
pub use adlc_pack_model::config::{
    At, MutationMode, REPOSITORY_CHECK_PACK, RepositoryCheck, RepositoryCheckKind, ReviewTests,
    SelectedScope, SelectedTest, TestFirstMode,
};
use serde_json::Value;
use std::path::Path;

pub const MISSING_TEST_COMMAND: &str = "The repository has no test.command.";
/// The most entries that `repositoryChecks` may hold.
const REPOSITORY_CHECKS: usize = 32;
/// The longest name of a repository check.
const REPOSITORY_CHECK_NAME_BYTES: usize = 64;

/// The text of the run's config ([`At::Run`]), or `None` when neither commit holds it.
pub fn run_config_text(top: &Path, run_dir: &Path) -> Result<Option<String>, PackError> {
    config_text(top, At::Run(run_dir)).map_err(|e| {
        PackError::new(
            format!(".adlc/config.json: Cannot read the run's config: {e}."),
            "Check that the run base commit is in the repository, then call done again.",
        )
    })
}

/// The text of `.adlc/config.json` at `at`, or `None` when it holds no such file.
fn config_text(top: &Path, at: At<'_>) -> Result<Option<String>, std::io::Error> {
    match at {
        At::Worktree => {
            match adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")) {
                Ok(text) => Ok(Some(text)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }
        At::Run(run_dir) => {
            let base = crate::changes::config_base(run_dir)
                .map_err(|e| std::io::Error::other(e.message))?;
            let read = |commit: &str| {
                crate::team_rules::base_text(top, commit, ".adlc/config.json")
                    .map_err(std::io::Error::other)
            };
            let at_base = read(&base)?;
            let has_command = at_base
                .as_deref()
                .is_some_and(|text| parse_test_settings(text).is_ok_and(|test| test.is_some()));
            if has_command {
                return Ok(at_base);
            }
            let head =
                crate::changes::git(top, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
                    .map_err(|e| std::io::Error::other(e.message))?;
            if !head.status.success() {
                return Ok(at_base);
            }
            let head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
            Ok(read(&head)?.or(at_base))
        }
    }
}

pub fn static_checks(
    top: &Path,
    at: At<'_>,
    packs: &[crate::manifest::Pack],
) -> Result<std::collections::BTreeMap<String, String>, PackError> {
    let text = match config_text(top, at) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(Default::default()),
        Err(e) => return Err(static_check_error(format!("Cannot read the file: {e}."))),
    };
    static_checks_from(&text, packs)
}

fn static_check_error(message: String) -> PackError {
    PackError::new(
        format!(".adlc/config.json: {message}"),
        "Set staticChecks to an object mapping known pack/check-id names to nonempty commands, then call done.",
    )
}

/// Pack checks that moved to repository checks (contract §11.1, "Repository checks").
/// The value is the `kind` that the repository check takes. Clippy takes none: it compiles
/// the code, so at `test-first` it would refuse a test that calls code that does not exist yet.
const RETIRED_STATIC_CHECKS: &[(&str, Option<&str>)] = &[
    ("rust/format", Some("format")),
    ("rust/clippy", None),
    ("ruby/rubocop", Some("lint")),
    ("python/ruff-format", Some("format")),
    ("python/ruff-check", Some("lint")),
];

/// Read static check overrides from config bytes already read by the caller.
pub fn static_checks_from(
    text: &str,
    packs: &[crate::manifest::Pack],
) -> Result<std::collections::BTreeMap<String, String>, PackError> {
    let error = static_check_error;
    let value: Value =
        serde_json::from_str(text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
    let object = value
        .as_object()
        .ok_or_else(|| error("Expected an object.".into()))?;
    let Some(overrides) = object.get("staticChecks") else {
        return Ok(Default::default());
    };
    let overrides = overrides
        .as_object()
        .ok_or_else(|| error("staticChecks must be an object.".into()))?;
    let mut commands = std::collections::BTreeMap::new();
    for (key, command) in overrides {
        if !packs.iter().any(|pack| {
            pack.static_checks
                .iter()
                .any(|check| *key == format!("{}/{}", pack.id, check.id))
        }) {
            if let Some((_, kind)) = RETIRED_STATIC_CHECKS
                .iter()
                .find(|(retired, _)| retired == key)
            {
                let entry = match kind {
                    Some(kind) => format!("with \"kind\": \"{kind}\""),
                    None => "without kind".into(),
                };
                return Err(error(format!(
                    "`{key}` is no longer a pack check. Add the command to repositoryChecks {entry}, then remove the staticChecks key."
                )));
            }
            return Err(error(format!("Unknown staticChecks key `{key}`.")));
        }
        let command = command
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                error(format!(
                    "staticChecks `{key}` must be a nonempty command string."
                ))
            })?;
        commands.insert(key.clone(), command.to_owned());
    }
    Ok(commands)
}

/// The repository checks of the config at `at`. A missing file holds none.
pub fn repository_checks(top: &Path, at: At<'_>) -> Result<Vec<RepositoryCheck>, PackError> {
    match config_text(top, at) {
        Ok(Some(text)) => repository_checks_from(&text),
        Ok(None) => Ok(Vec::new()),
        Err(e) => Err(repository_check_error(format!(
            "Cannot read the file: {e}."
        ))),
    }
}

fn repository_check_error(message: String) -> PackError {
    PackError::new(
        format!(".adlc/config.json: {message}"),
        format!(
            "Set repositoryChecks to a list of at most {REPOSITORY_CHECKS} {{name, command}} entries, each with an optional nonempty paths list of relative path globs, an optional kind \"format\" or \"lint\", and an optional covers list of check keys, then call done."
        ),
    )
}

/// Refuse a `covers` key of a repository check that names no check of `checks` or `packs`,
/// or that covers an in-process `adlc-lint` pack check, which ADLC runs itself.
pub fn validate_repository_covers(
    checks: &[RepositoryCheck],
    packs: &[crate::manifest::Pack],
) -> Result<(), PackError> {
    let error = repository_check_error;
    for (index, check) in checks.iter().enumerate() {
        let own_format = check.kind == Some(RepositoryCheckKind::Format);
        for key in &check.covers {
            let Some((pack, id)) = key.split_once('/') else {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: `{key}` must be a check key `<pack>/<id>` with plain ASCII names, such as rust/check."
                )));
            };
            if pack == REPOSITORY_CHECK_PACK {
                let Some(target) = checks.iter().find(|target| target.name == id) else {
                    return Err(error(format!(
                        "repositoryChecks[{index}].covers: unknown repository check `{key}`; name a check from repositoryChecks or remove it."
                    )));
                };
                let target_format = target.kind == Some(RepositoryCheckKind::Format);
                if own_format && !target_format {
                    return Err(error(format!(
                        "repositoryChecks[{index}].covers: format check `{}` can cover only a format check, but `{key}` is not a format check; remove it or cover a format check.",
                        check.name
                    )));
                }
                if !own_format && target_format {
                    return Err(error(format!(
                        "repositoryChecks[{index}].covers: non-format check `{}` can cover only a non-format check, but `{key}` is a format check; remove it or use a format check.",
                        check.name
                    )));
                }
                continue;
            }
            let Some(definition) = packs.iter().find(|candidate| candidate.id == pack) else {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: unknown pack `{pack}` in `{key}`; name a built-in pack id or repository."
                )));
            };
            let Some(target) = definition
                .static_checks
                .iter()
                .find(|candidate| candidate.id == id)
            else {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: `{key}` names no check of pack `{pack}`; name a check id from its staticChecks or remove it."
                )));
            };
            if target.lint.is_some() {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: `{key}` is an in-process adlc-lint check, which ADLC runs itself and cannot be covered. Remove `{key}` from covers or cover a command check."
                )));
            }
            if own_format && !target.format {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: format check `{}` can cover only a format check, but `{key}` is not a format check; remove it or cover a format check.",
                    check.name
                )));
            }
            if !own_format && target.format {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: non-format check `{}` can cover only a non-format check, but `{key}` is a format check; remove it or use a format check.",
                    check.name
                )));
            }
        }
    }
    Ok(())
}

/// Read `repositoryChecks` from config bytes already read by the caller.
pub fn repository_checks_from(text: &str) -> Result<Vec<RepositoryCheck>, PackError> {
    let error = repository_check_error;
    let value: Value =
        serde_json::from_str(text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
    let Some(list) = value
        .as_object()
        .ok_or_else(|| error("Expected an object.".into()))?
        .get("repositoryChecks")
    else {
        return Ok(Vec::new());
    };
    let list = list
        .as_array()
        .filter(|list| list.len() <= REPOSITORY_CHECKS)
        .ok_or_else(|| {
            error(format!(
                "repositoryChecks must be a list of at most {REPOSITORY_CHECKS} entries."
            ))
        })?;
    let mut checks: Vec<RepositoryCheck> = Vec::new();
    for (index, entry) in list.iter().enumerate() {
        let field = format!("repositoryChecks[{index}]");
        let entry = entry
            .as_object()
            .ok_or_else(|| error(format!("{field} must be an object.")))?;
        if let Some(key) = entry
            .keys()
            .find(|key| !["name", "command", "paths", "kind", "covers"].contains(&key.as_str()))
        {
            return Err(error(format!(
                "Unknown {field}.{key}; an entry accepts only name, command, paths, kind and covers."
            )));
        }
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= REPOSITORY_CHECK_NAME_BYTES
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
            .ok_or_else(|| {
                error(format!(
                    "{field}.name must be 1 to {REPOSITORY_CHECK_NAME_BYTES} ASCII letters, digits, `-` or `_`."
                ))
            })?;
        if checks.iter().any(|check| check.name == name) {
            return Err(error(format!("{field}.name repeats the name `{name}`.")));
        }
        let command = entry
            .get("command")
            .and_then(Value::as_str)
            .filter(|command| !command.trim().is_empty())
            .ok_or_else(|| error(format!("{field}.command must be a nonempty string.")))?;
        let paths = match entry.get("paths") {
            None => None,
            Some(paths) => {
                let paths = paths
                    .as_array()
                    .filter(|paths| !paths.is_empty())
                    .ok_or_else(|| {
                        error(format!(
                            "{field}.paths must be a nonempty list of relative path globs."
                        ))
                    })?;
                let globs = paths
                    .iter()
                    .map(|path| {
                        let path = path.as_str().ok_or_else(|| {
                            error(format!("{field}.paths must contain relative path globs."))
                        })?;
                        adlc_paths::config::relative_pattern(path)
                            .map_err(|e| error(format!("{field}.paths: {e}")))?;
                        Ok(path.to_owned())
                    })
                    .collect::<Result<Vec<_>, PackError>>()?;
                Some(globs)
            }
        };
        let kind = match entry.get("kind") {
            None => None,
            Some(kind) => Some(
                kind.as_str()
                    .and_then(RepositoryCheckKind::parse)
                    .ok_or_else(|| {
                        error(format!(
                            "{field}.kind must be \"format\" or \"lint\", the only kinds a repository check accepts."
                        ))
                    })?,
            ),
        };
        let covers = match entry.get("covers") {
            None => Vec::new(),
            Some(covers) => {
                let list = covers
                    .as_array()
                    .filter(|list| !list.is_empty())
                    .ok_or_else(|| {
                        error(format!(
                            "{field}.covers must be a nonempty list of check keys such as rust/check; remove covers or add one."
                        ))
                    })?;
                let plain = |part: &str| {
                    !part.is_empty()
                        && part
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                };
                let mut found = Vec::new();
                for value in list {
                    let key = value.as_str().ok_or_else(|| {
                        error(format!(
                            "{field}.covers entries must be strings such as rust/check."
                        ))
                    })?;
                    let Some((pack, id)) = key.split_once('/') else {
                        return Err(error(format!(
                            "{field}.covers: `{key}` must be a check key `<pack>/<id>` with plain ASCII names, such as rust/check."
                        )));
                    };
                    if !plain(pack) || !plain(id) {
                        return Err(error(format!(
                            "{field}.covers: `{key}` must be a check key `<pack>/<id>` with plain ASCII names, such as rust/check."
                        )));
                    }
                    if key == format!("{REPOSITORY_CHECK_PACK}/{name}") {
                        return Err(error(format!(
                            "{field}.covers: `{key}` cannot cover the check itself; remove it."
                        )));
                    }
                    if found.iter().any(|entry| entry == key) {
                        return Err(error(format!(
                            "{field}.covers repeats `{key}`; list each covered check once."
                        )));
                    }
                    if pack != REPOSITORY_CHECK_PACK
                        && crate::manifest::builtin()
                            .is_ok_and(|packs| !packs.iter().any(|known| known.id == pack))
                    {
                        return Err(error(format!(
                            "{field}.covers: unknown pack `{pack}` in `{key}`; name a built-in pack id or repository."
                        )));
                    }
                    found.push(key.to_owned());
                }
                found
            }
        };
        checks.push(RepositoryCheck {
            name: name.to_owned(),
            command: command.to_owned(),
            paths,
            kind,
            covers,
        });
    }
    for (index, check) in checks.iter().enumerate() {
        for key in &check.covers {
            let (pack, id) = key.split_once('/').expect("covers key was validated");
            if pack != REPOSITORY_CHECK_PACK {
                continue;
            }
            let Some(target) = checks.iter().find(|target| target.name == id) else {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: unknown repository check `{key}`; name a check from repositoryChecks or remove it."
                )));
            };
            let own_format = check.kind == Some(RepositoryCheckKind::Format);
            let target_format = target.kind == Some(RepositoryCheckKind::Format);
            if own_format && !target_format {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: format check `{}` can cover only a format check, but `{key}` is not a format check; remove it or cover a format check.",
                    check.name
                )));
            }
            if !own_format && target_format {
                return Err(error(format!(
                    "repositoryChecks[{index}].covers: non-format check `{}` can cover only a non-format check, but `{key}` is a format check; remove it or use a format check.",
                    check.name
                )));
            }
        }
    }
    let graph: Vec<Vec<usize>> = checks
        .iter()
        .map(|check| {
            check
                .covers
                .iter()
                .filter_map(|key| {
                    let (pack, id) = key.split_once('/')?;
                    if pack != REPOSITORY_CHECK_PACK {
                        return None;
                    }
                    checks.iter().position(|target| target.name == id)
                })
                .collect()
        })
        .collect();
    if let Some((from, cycle)) = find_cover_cycle(&graph) {
        let bad = format!(
            "{REPOSITORY_CHECK_PACK}/{}",
            checks[*cycle.last().expect("a cycle has a node")].name
        );
        let chain = cycle
            .iter()
            .map(|&index| format!("{REPOSITORY_CHECK_PACK}/{}", checks[index].name))
            .collect::<Vec<_>>()
            .join(" -> ");
        return Err(error(format!(
            "repositoryChecks[{from}].covers: `{bad}` makes a cover cycle (`{chain}`); remove one of the covers."
        )));
    }
    Ok(checks)
}

fn find_cover_cycle(graph: &[Vec<usize>]) -> Option<(usize, Vec<usize>)> {
    fn visit(
        node: usize,
        graph: &[Vec<usize>],
        state: &mut [u8],
        stack: &mut Vec<usize>,
    ) -> Option<(usize, Vec<usize>)> {
        state[node] = 1;
        stack.push(node);
        for &next in &graph[node] {
            if state[next] == 1 {
                let at = stack
                    .iter()
                    .position(|&item| item == next)
                    .expect("a visiting node is on the stack");
                let mut cycle = stack[at..].to_vec();
                cycle.push(next);
                return Some((node, cycle));
            }
            if state[next] == 0
                && let Some(found) = visit(next, graph, state, stack)
            {
                return Some(found);
            }
        }
        stack.pop();
        state[node] = 2;
        None
    }
    let mut state = vec![0u8; graph.len()];
    for start in 0..graph.len() {
        if state[start] == 0 {
            let mut stack = Vec::new();
            if let Some(found) = visit(start, graph, &mut state, &mut stack) {
                return Some(found);
            }
        }
    }
    None
}

/// The per-test result formats that the repository turns on, by pack id.
/// A missing file or setting turns on none.
pub fn test_results(
    top: &Path,
    at: At<'_>,
    packs: &[crate::manifest::Pack],
) -> Result<std::collections::BTreeMap<String, String>, PackError> {
    match config_text(top, at) {
        Ok(Some(text)) => test_results_from(&text, packs),
        Ok(None) => Ok(Default::default()),
        Err(e) => Err(results_error(format!("Cannot read the file: {e}."))),
    }
}

fn results_error(message: String) -> PackError {
    PackError::new(
        format!(".adlc/config.json: {message}"),
        "Set test.results to an object mapping a shipped pack id to \"junit\", \"tap\" or \"libtest-json\", then call done.",
    )
}

/// Read `test.results` from config bytes already read by the caller.
pub fn test_results_from(
    text: &str,
    packs: &[crate::manifest::Pack],
) -> Result<std::collections::BTreeMap<String, String>, PackError> {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return Ok(Default::default());
    };
    let Some(results) = value.get("test").and_then(|test| test.get("results")) else {
        return Ok(Default::default());
    };
    let results = results
        .as_object()
        .ok_or_else(|| results_error("test.results must be an object.".into()))?;
    let mut formats = std::collections::BTreeMap::new();
    for (id, format) in results {
        if !packs.iter().any(|pack| pack.id == *id) {
            return Err(results_error(format!(
                "Unknown pack `{id}` in test.results."
            )));
        }
        match format.as_str() {
            Some(format) if crate::test_results::readable(format) => {
                formats.insert(id.clone(), format.to_owned());
            }
            _ => {
                return Err(results_error(format!(
                    "test.results.{id} must be \"junit\", \"tap\" or \"libtest-json\", the formats ADLC reads."
                )));
            }
        }
    }
    Ok(formats)
}

/// Repository `test.onFailure`: what ADLC does when a check fails after plan approval.
/// `flag` (the default) records the failure and goes on; `ask` keeps every owner question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnFailureSetting {
    #[default]
    Flag,
    Ask,
}

impl OnFailureSetting {
    pub fn id(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Ask => "ask",
        }
    }
}

/// Repository `test.onFailure`, with `test.knownBaseFailures` read as `flag` for `"warn"` and
/// `ask` for `"ask"`. A config that sets both keys to different values is refused. The key is
/// read even when `test.command` is absent.
pub fn test_on_failure(top: &Path, at: At<'_>) -> Result<OnFailureSetting, PackError> {
    let text = match config_text(top, at) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(OnFailureSetting::default()),
        Err(e) => {
            return Err(PackError::new(
                format!(".adlc/config.json: Cannot read the file: {e}."),
                "Make .adlc/config.json readable, then call done.",
            ));
        }
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        PackError::new(
            format!(".adlc/config.json: Invalid JSON: {error}."),
            "Fix .adlc/config.json, then call done.",
        )
    })?;
    let Some(test) = value.get("test") else {
        return Ok(OnFailureSetting::default());
    };
    let test = test.as_object().ok_or_else(|| {
        PackError::new(
            ".adlc/config.json: test must be an object.",
            "Set test to an object, then call done.",
        )
    })?;
    let _ = known_base_failures_of(test)?;
    on_failure_of(test)
}

/// Repository `test.selection` (contract §11.1, "Related test selection").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestSelection {
    Auto,
    Configured,
    Related,
}

impl TestSelection {
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Configured => "configured",
            Self::Related => "related",
        }
    }
}

/// Repository `test.knownBaseFailures`: what `build` does when every failed test is a
/// known base failure that the base passes or fails with other lines in this check. `warn`
/// (the default) passes the build with a warning; `ask` keeps today's path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KnownBaseFailuresSetting {
    #[default]
    Warn,
    Ask,
}

impl KnownBaseFailuresSetting {
    pub fn id(self) -> &'static str {
        match self {
            Self::Warn => "warn",
            Self::Ask => "ask",
        }
    }
}

/// Repository `test.knownBaseFailures`. Absent means `warn`.
pub fn test_known_base_failures(
    top: &Path,
    at: At<'_>,
) -> Result<KnownBaseFailuresSetting, PackError> {
    Ok(test_config(top, at)?
        .map(|test| test.known_base_failures)
        .unwrap_or_default())
}

/// Repository `test.selection`. A run reads this setting only from its config commit, even
/// when a later commit repairs a missing `test.command`. A missing key is `"auto"`.
pub fn test_selection(top: &Path, at: At<'_>) -> Result<TestSelection, PackError> {
    let text = match at {
        At::Run(run_dir) => {
            let base = crate::changes::config_base(run_dir)?;
            crate::team_rules::base_text(top, &base, ".adlc/config.json").map_err(|message| {
                PackError::new(message, "Restore the run base and call done again.")
            })?
        }
        At::Worktree => config_text(top, at).map_err(|error| {
            PackError::new(
                format!(".adlc/config.json: Cannot read the file: {error}."),
                "Make .adlc/config.json readable, then call done.",
            )
        })?,
    };
    let Some(text) = text else {
        return Ok(TestSelection::Auto);
    };
    let value: Value = serde_json::from_str(&text).map_err(|error| {
        PackError::new(
            format!(".adlc/config.json: Invalid JSON: {error}."),
            "Fix .adlc/config.json, then call done.",
        )
    })?;
    let object = value.as_object().ok_or_else(|| {
        PackError::new(
            ".adlc/config.json: Expected an object.",
            "Fix .adlc/config.json, then call done.",
        )
    })?;
    let Some(test) = object.get("test") else {
        return Ok(TestSelection::Auto);
    };
    let test = test.as_object().ok_or_else(|| {
        PackError::new(
            ".adlc/config.json: test must be an object.",
            "Set test to an object, then call done.",
        )
    })?;
    test_selection_of(test)
}

fn test_selection_of(test: &serde_json::Map<String, Value>) -> Result<TestSelection, PackError> {
    match test.get("selection") {
        None => Ok(TestSelection::Auto),
        Some(Value::String(value)) if value == "auto" => Ok(TestSelection::Auto),
        Some(Value::String(value)) if value == "configured" => Ok(TestSelection::Configured),
        Some(Value::String(value)) if value == "related" => Ok(TestSelection::Related),
        Some(_) => Err(PackError::new(
            ".adlc/config.json: test.selection must be \"auto\", \"configured\" or \"related\".",
            "Set test.selection to \"auto\", \"configured\" or \"related\", then call done.",
        )),
    }
}

pub fn test_command(top: &Path, at: At<'_>) -> Result<Option<String>, PackError> {
    Ok(test_config(top, at)?.map(|test| test.command))
}

/// The repository-wide `test.gitConfig` setting. The run reads it from its config commit,
/// like the other test settings. Absent means [`GitConfig::Isolated`].
pub fn test_git_config(top: &Path, at: At<'_>) -> Result<GitConfig, PackError> {
    Ok(test_config(top, at)?
        .map(|test| test.git_config)
        .unwrap_or_default())
}

/// One configured `test.scopes` entry: its path globs and test command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestScopeEntry {
    pub paths: Vec<String>,
    pub command: String,
}

/// The configured `test.scopes` entries, in config order. Empty without a test config.
pub fn test_scope_entries(top: &Path, at: At<'_>) -> Result<Vec<TestScopeEntry>, PackError> {
    Ok(test_config(top, at)?
        .map(|test| {
            test.scopes
                .into_iter()
                .map(|scope| TestScopeEntry {
                    paths: coverage_paths(scope.paths),
                    command: scope.command,
                })
                .collect()
        })
        .unwrap_or_default())
}

/// The paths of each `test.scopes` entry. Empty without a test config.
pub fn test_scope_paths(top: &Path, at: At<'_>) -> Result<Vec<Vec<String>>, PackError> {
    Ok(test_scope_entries(top, at)?
        .into_iter()
        .map(|scope| scope.paths)
        .collect())
}

/// The globs of `test.ciOnlyPaths`. Empty without that setting.
pub fn test_ci_only_paths(top: &Path, at: At<'_>) -> Result<Vec<String>, PackError> {
    Ok(test_config(top, at)?
        .map(|test| test.ci_only_paths)
        .unwrap_or_default())
}

/// One configured `test.scopes` entry for test result reuse (contract §11.1, "Test results
/// reuse"). `dependents` are indexes of entries that name this entry's command as a
/// dependent, already resolved from names.
pub(crate) struct ScopeRule {
    pub paths: Vec<String>,
    pub command: String,
    pub dependents: Vec<usize>,
}

/// The configured `test.scopes` entries, in config order.
pub(crate) fn test_scope_rules(top: &Path, at: At<'_>) -> Result<Vec<ScopeRule>, PackError> {
    Ok(test_config(top, at)?
        .map(|test| {
            test.scopes
                .into_iter()
                .map(|scope| ScopeRule {
                    paths: coverage_paths(scope.paths),
                    command: scope.command,
                    dependents: scope.dependents,
                })
                .collect()
        })
        .unwrap_or_default())
}

pub fn test_commands(top: &Path, at: At<'_>) -> Result<Vec<String>, PackError> {
    Ok(commands(test_config(top, at)?))
}

/// Read test commands from config bytes already read by the caller.
pub fn test_commands_from(text: &str) -> Result<Vec<String>, PackError> {
    Ok(commands(parse_test_settings(text)?))
}

fn commands(test: Option<TestSettings>) -> Vec<String> {
    test.into_iter()
        .flat_map(|test| {
            std::iter::once(test.command).chain(test.scopes.into_iter().map(|scope| scope.command))
        })
        .collect()
}

pub fn check_test_settings(text: &str) -> Result<(), PackError> {
    let check = |field: &str, command: &str| {
        crate::command::parse(command).map(|_| ()).map_err(|error| {
            PackError::new(
                format!(".adlc/config.json: {field}: {}", error.message),
                format!(
                    "Fix {field} in .adlc/config.json, or call a repository script, then call done."
                ),
            )
        })
    };
    // Overrides run through the same runner; key and pack checks stay with their reader.
    if let Some(overrides) = serde_json::from_str::<Value>(text).ok().and_then(|value| {
        value
            .get("staticChecks")
            .and_then(Value::as_object)
            .cloned()
    }) {
        for (key, command) in &overrides {
            let field = format!("staticChecks.{key}");
            match command.as_str() {
                Some(command) => check(&field, command)?,
                None => {
                    return Err(PackError::new(
                        format!(".adlc/config.json: {field} must be a nonempty command string."),
                        format!(
                            "Set {field} in .adlc/config.json to a command, or call a repository script, then call done."
                        ),
                    ));
                }
            }
        }
    }
    let repository_checks = repository_checks_from(text)?;
    for (index, repository) in repository_checks.iter().enumerate() {
        check(
            &format!("repositoryChecks[{index}].command"),
            &repository.command,
        )?;
    }
    if let Ok(packs) = crate::manifest::builtin() {
        validate_repository_covers(&repository_checks, packs)?;
        test_results_from(text, packs)?;
    }
    crate::test_data::TestData::from_config(Some(text))?;
    let Some(test) = parse_test_settings(text)? else {
        return Ok(());
    };
    check("test.command", &test.command)?;
    for (index, scope) in test.scopes.iter().enumerate() {
        // A templated command runs with a safe one-segment value in place of `{name}`.
        check(
            &format!("test.scopes[{index}].command"),
            &scope.command.replace(SCOPE_NAME, "name"),
        )?;
    }
    Ok(())
}

/// The strict check for the repository's `.adlc/config.json`. A missing file, or one that
/// is not JSON, passes: the step that runs the test command refuses those itself.
pub fn check_repo_test_settings(top: &Path) -> Result<(), PackError> {
    match adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")) {
        Ok(text) if serde_json::from_str::<serde_json::Value>(&text).is_err() => Ok(()),
        Ok(text) => check_test_settings(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!(".adlc/config.json: Cannot read the file: {e}."),
            "Make .adlc/config.json readable, then call done.",
        )),
    }
}

/// The `test` keys that change how the tests run. A change to `.adlc/config.json` that
/// changes one of them runs `test.command` (contract §11.1, "Scoped test commands", rule 3).
const TEST_RUN_KEYS: [&str; 4] = ["command", "results", "dataFiles", "gitConfig"];

/// What a change to `.adlc/config.json` does to the test run (contract §11.1, "Scoped test
/// commands", rule 3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigChange {
    /// One of [`TEST_RUN_KEYS`] differs from the run base, or ADLC cannot read either side.
    RunsTests,
    /// Only `test.command` differs, as a repair: the base had no `test.command`, and the
    /// working value matches the committed command that `config_text(At::Run)` reads.
    Repair,
    /// No key of [`TEST_RUN_KEYS`] differs.
    KeepsTests,
}

/// How the working-tree `.adlc/config.json` changes the test run, against the run base.
fn config_change(top: &Path, run_dir: &Path) -> ConfigChange {
    use ConfigChange::{KeepsTests, Repair, RunsTests};
    let Ok(work_text) = adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json"))
    else {
        return RunsTests;
    };
    let Ok(work @ Value::Object(_)) = serde_json::from_str::<Value>(&work_text) else {
        return RunsTests;
    };
    let Ok(base) = crate::changes::base(run_dir) else {
        return RunsTests;
    };
    let Ok(base_text) = crate::team_rules::base_text(top, &base, ".adlc/config.json") else {
        return RunsTests;
    };
    let base_value = match &base_text {
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(value @ Value::Object(_)) => value,
            _ => return RunsTests,
        },
        None => Value::Object(serde_json::Map::new()),
    };
    let base_has_command = base_text
        .as_deref()
        .is_some_and(|text| parse_test_settings(text).is_ok_and(|test| test.is_some()));
    let repaired = if base_has_command {
        None
    } else {
        config_text(top, At::Run(run_dir))
            .ok()
            .flatten()
            .and_then(|text| parse_test_settings(&text).ok().flatten())
            .map(|settings| settings.command)
    };
    let key_of =
        |value: &Value, key: &str| value.get("test").and_then(|test| test.get(key)).cloned();
    let mut change = KeepsTests;
    for key in TEST_RUN_KEYS {
        let at_work = key_of(&work, key);
        if key_of(&base_value, key) == at_work {
            continue;
        }
        if key == "command"
            && repaired.is_some()
            && at_work.as_ref().and_then(Value::as_str) == repaired.as_deref()
        {
            change = Repair;
        } else {
            return RunsTests;
        }
    }
    change
}

/// The placeholder of a templated `test.scopes` entry: one path segment that ADLC captures
/// from a changed file and writes into the command (contract §11.1, "Templated scopes").
pub const SCOPE_NAME: &str = "{name}";

#[derive(Clone)]
struct ScopedCommand {
    paths: Vec<String>,
    command: String,
    /// Indexes of the scopes that `dependents` names. Only review reruns read them.
    dependents: Vec<usize>,
    /// Whether `paths` and `command` hold [`SCOPE_NAME`].
    templated: bool,
}
struct TestSettings {
    command: String,
    scopes: Vec<ScopedCommand>,
    git_config: GitConfig,
    known_base_failures: KnownBaseFailuresSetting,
    /// `test.ciOnlyPaths`: changed files that select no local test command unless a more
    /// specific scope path covers them.
    ci_only_paths: Vec<String>,
}

/// The globs of a scope for a coverage check outside one selection: a templated path
/// covers any value of its placeholder.
fn coverage_paths(paths: Vec<String>) -> Vec<String> {
    paths
        .into_iter()
        .map(|path| path.replace(SCOPE_NAME, "*"))
        .collect()
}

/// The value that the templated glob `pattern` captures from `file`, when the glob covers the
/// file with that value and the value passes the safe-name check of derived scopes.
fn template_capture(pattern: &str, file: &str) -> Option<String> {
    let segment = pattern.split('/').position(|part| part == SCOPE_NAME)?;
    let value = file.split('/').nth(segment)?;
    (crate::scope_derive::safe_segment(value)
        && adlc_paths::glob::matches(&pattern.replace(SCOPE_NAME, value), file))
    .then(|| value.to_owned())
}

/// `scopes` with each templated entry replaced by one entry for each value that it captures
/// from `files`, in value order. An entry keeps its place in config order, and
/// `dependents` keep pointing at the same configured entries.
fn expand_templates(scopes: &[ScopedCommand], files: &[&String]) -> Vec<ScopedCommand> {
    let instances: Vec<Vec<ScopedCommand>> = scopes
        .iter()
        .map(|scope| {
            if !scope.templated {
                return vec![scope.clone()];
            }
            let values: std::collections::BTreeSet<String> = files
                .iter()
                .flat_map(|file| {
                    scope
                        .paths
                        .iter()
                        .filter_map(|pattern| template_capture(pattern, file))
                })
                .collect();
            values
                .into_iter()
                .map(|value| ScopedCommand {
                    paths: scope
                        .paths
                        .iter()
                        .map(|path| path.replace(SCOPE_NAME, &value))
                        .collect(),
                    command: scope.command.replace(SCOPE_NAME, &value),
                    dependents: Vec::new(),
                    templated: false,
                })
                .collect()
        })
        .collect();
    let mut start = Vec::with_capacity(instances.len());
    let mut next = 0;
    for list in &instances {
        start.push(next);
        next += list.len();
    }
    instances
        .into_iter()
        .flatten()
        .map(|mut scope| {
            // Only a configured entry has dependents, and each names a configured entry.
            scope.dependents = scope.dependents.iter().map(|&index| start[index]).collect();
            scope
        })
        .collect()
}

/// The length of the literal prefix of the most specific glob of `patterns` that matches
/// `path`: the bytes before its first `*`. `None` when no glob matches.
fn most_specific(patterns: &[String], path: &str) -> Option<usize> {
    patterns
        .iter()
        .filter(|pattern| adlc_paths::glob::matches(pattern, path))
        .map(|pattern| pattern.find('*').unwrap_or(pattern.len()))
        .max()
}

/// The changed files that `test.ciOnlyPaths` takes out of `files`. Files that a more specific
/// `test.scopes` path covers, changed test files, test data files, frozen tests and the
/// affected tests of the plan stay. Without the setting, or when ADLC cannot read the packs
/// or the test data, no file leaves.
fn take_ci_only(
    top: &Path,
    at: At<'_>,
    test: &TestSettings,
    input: &TestSelectionInput<'_>,
    files: &mut Vec<&String>,
) -> Vec<String> {
    if test.ci_only_paths.is_empty() {
        return Vec::new();
    }
    let Ok(packs) = crate::manifest::builtin() else {
        return Vec::new();
    };
    let Ok(data) = config_text(top, at)
        .map_err(|error| PackError::new(error.to_string(), ""))
        .and_then(|text| crate::test_data::TestData::from_config(text.as_deref()))
    else {
        return Vec::new();
    };
    // When a file matches both a CI-only glob and a configured scope, the more specific glob
    // wins: the one with the longer literal prefix. A tie keeps the file CI-only, so a CI-only
    // glob can still carve a file out of a broader scope.
    let scopes = expand_templates(&test.scopes, files.as_slice());
    let ci_only_wins = |file: &str| {
        let Some(ci_only) = most_specific(&test.ci_only_paths, file) else {
            return false;
        };
        scopes
            .iter()
            .filter_map(|scope| most_specific(&scope.paths, file))
            .max()
            .is_none_or(|scoped| scoped <= ci_only)
    };
    let mut ci_only = Vec::new();
    files.retain(|file| {
        let skip = input.changed.contains(file)
            && !input.frozen.contains(file)
            && !input.affected.contains(file)
            && ci_only_wins(file)
            && !crate::test_data::is_test_or_data(packs, &data, file);
        if skip {
            ci_only.push((*file).clone());
        }
        !skip
    });
    ci_only
}

fn greedy_cover(scopes: &[ScopedCommand], files: &[&String]) -> Vec<usize> {
    let covers =
        |scope: &ScopedCommand, file: &str| adlc_paths::glob::any_match(&scope.paths, file);
    let mut uncovered = files.to_vec();
    let mut picked = Vec::new();
    while !uncovered.is_empty() {
        let mut best: Option<(usize, usize)> = None;
        for (index, scope) in scopes.iter().enumerate() {
            if picked.contains(&index) {
                continue;
            }
            let count = uncovered.iter().filter(|file| covers(scope, file)).count();
            if count > best.map_or(0, |(_, most)| most) {
                best = Some((index, count));
            }
        }
        let (index, _) = best.expect("every file has a covering entry");
        uncovered.retain(|file| !covers(&scopes[index], file));
        picked.push(index);
    }
    picked.sort_unstable();
    picked
}

/// The files that one selection considers: the changed files, the frozen test files and the
/// affected test files of the approved plan.
pub struct TestSelectionInput<'a> {
    pub changed: &'a [String],
    pub frozen: &'a [String],
    pub affected: &'a [String],
}

/// Select test commands for the change, excluding run data. Each entry that covers every
/// file runs, in config order. When no entry covers every file but each file has a covering entry,
/// entries are picked greedily: each pick covers the most files not yet covered, and the
/// earlier entry wins a tie. The picks run in config order. Each selected configured entry
/// also selects the entries it names in `dependents`, transitively. Uncovered files try
/// core-derived workspace scopes and related-test fallbacks before falling back to
/// `test.command`.
pub fn select_test_command(
    top: &Path,
    at: At<'_>,
    files: &[String],
) -> Result<Option<SelectedTest>, PackError> {
    select_shared(
        top,
        at,
        &TestSelectionInput {
            changed: files,
            frozen: &[],
            affected: &[],
        },
    )
}

/// Select the test commands of mutation. It matches [`select_test_command`], except that
/// when `test.command` limits itself to the change, rule 7 still derives workspace
/// sub-package scopes (contract §11.1, "Mutation: scope commands").
pub fn select_mutation_test_command(
    top: &Path,
    at: At<'_>,
    files: &[String],
) -> Result<Option<SelectedTest>, PackError> {
    select_shared_with(
        top,
        at,
        &TestSelectionInput {
            changed: files,
            frozen: &[],
            affected: &[],
        },
        true,
    )
}

/// The one selection function that build, test-first, base-proof and the review quick rerun
/// share (contract §11.1, "Scoped test commands" and "Quick test rerun after a fix").
pub fn select_shared(
    top: &Path,
    at: At<'_>,
    input: &TestSelectionInput<'_>,
) -> Result<Option<SelectedTest>, PackError> {
    select_shared_with(top, at, input, false)
}

fn select_shared_with(
    top: &Path,
    at: At<'_>,
    input: &TestSelectionInput<'_>,
    mutation: bool,
) -> Result<Option<SelectedTest>, PackError> {
    let Some(test) = test_config(top, at)? else {
        return Ok(None);
    };
    let mut combined: Vec<&String> = Vec::new();
    for file in input
        .changed
        .iter()
        .chain(input.frozen)
        .chain(input.affected)
    {
        if !combined.contains(&file) {
            combined.push(file);
        }
    }
    let mut files: Vec<&String> = combined
        .into_iter()
        .filter(|file| !adlc_signals::ignored(file))
        .collect();
    let full = || SelectedTest {
        command: test.command.clone(),
        paths: None,
        more: Vec::new(),
        uncovered: Vec::new(),
        partial: Vec::new(),
        derived: false,
        skipped: false,
        ci_only: Vec::new(),
        config_keeps_tests: false,
    };
    let mut config_keeps_tests = false;
    if files
        .iter()
        .any(|file| file.as_str() == ".adlc/config.json")
    {
        let change = match at {
            At::Run(run_dir) => config_change(top, run_dir),
            At::Worktree => ConfigChange::RunsTests,
        };
        if change == ConfigChange::RunsTests {
            return Ok(Some(full()));
        }
        config_keeps_tests = change == ConfigChange::KeepsTests;
        files.retain(|file| file.as_str() != ".adlc/config.json");
    }
    let ci_only = take_ci_only(top, at, &test, input, &mut files);
    if files.is_empty() {
        return Ok(Some(SelectedTest {
            ci_only,
            config_keeps_tests,
            ..full()
        }));
    }
    let scopes = expand_templates(&test.scopes, &files);
    let covers =
        |scope: &ScopedCommand, file: &str| adlc_paths::glob::any_match(&scope.paths, file);
    let configured = |index: usize| SelectedScope {
        command: scopes[index].command.clone(),
        paths: scopes[index].paths.clone(),
        derived: false,
    };
    // Every entry that covers every file runs, each once, in config order (rule 5).
    let covering: Vec<usize> = (0..scopes.len())
        .filter(|&index| files.iter().all(|file| covers(&scopes[index], file)))
        .collect();
    let selected_scopes: Vec<SelectedScope> = if covering.is_empty() {
        let uncovered: Vec<&str> = files
            .iter()
            .filter(|file| !scopes.iter().any(|scope| covers(scope, file)))
            .map(|file| file.as_str())
            .collect();
        if uncovered.is_empty() {
            greedy_cover(&scopes, &files)
                .into_iter()
                .map(configured)
                .collect()
        } else {
            let base = match at {
                At::Run(run_dir) => crate::changes::base(run_dir).ok(),
                At::Worktree => None,
            };
            let derived = if mutation
                && crate::auto_selection::limits_to_changes(top, base.as_deref(), &test.command)
            {
                crate::scope_derive::derive_workspace_packages(
                    top,
                    base.as_deref(),
                    &test.command,
                    &uncovered,
                )
            } else {
                crate::scope_derive::derive_for_uncovered(
                    top,
                    base.as_deref(),
                    &test.command,
                    &uncovered,
                )
            };
            let covered_by_config: Vec<&String> = files
                .iter()
                .copied()
                .filter(|file| scopes.iter().any(|scope| covers(scope, file)))
                .collect();
            let derived = crate::scope_derive::with_explicit_targets(
                top,
                at,
                base.as_deref(),
                &test.command,
                !covered_by_config.is_empty(),
                derived,
            );
            let mut picked: Vec<SelectedScope> = if covered_by_config.is_empty() {
                Vec::new()
            } else {
                greedy_cover(&scopes, &covered_by_config)
                    .into_iter()
                    .map(configured)
                    .collect()
            };
            for scope in derived.scopes {
                picked.push(SelectedScope {
                    command: scope.command,
                    paths: scope.paths,
                    derived: true,
                });
            }
            if !derived.remaining.is_empty() {
                // Rule 8 runs test.command for the uncovered files. Keep the entries
                // that cover the other files for mutation and, for inert files, build.
                return Ok(Some(SelectedTest {
                    uncovered: derived.remaining,
                    partial: picked,
                    ci_only,
                    config_keeps_tests,
                    ..full()
                }));
            }
            picked
        }
    } else {
        covering.into_iter().map(configured).collect()
    };
    let derived_scopes: Vec<SelectedScope> = selected_scopes
        .iter()
        .filter(|scope| scope.derived)
        .cloned()
        .collect();
    let starts: Vec<usize> = selected_scopes
        .iter()
        .filter(|scope| !scope.derived)
        .filter_map(|scope| {
            scopes.iter().position(|candidate| {
                candidate.command == scope.command && candidate.paths == scope.paths
            })
        })
        .collect();
    let selected = with_dependents(&scopes, starts);
    let mut ordered: Vec<SelectedScope> = scopes
        .iter()
        .enumerate()
        .filter(|(index, _)| selected.get(*index).copied().unwrap_or(false))
        .map(|(_, scope)| SelectedScope {
            command: scope.command.clone(),
            paths: scope.paths.clone(),
            derived: false,
        })
        .collect();
    ordered.extend(derived_scopes);
    let mut ordered = ordered.into_iter();
    let first = ordered.next().expect("one selected entry");
    Ok(Some(SelectedTest {
        command: first.command,
        paths: Some(first.paths),
        more: ordered.collect(),
        uncovered: Vec::new(),
        partial: Vec::new(),
        derived: first.derived,
        skipped: false,
        ci_only,
        config_keeps_tests,
    }))
}

/// Review uses scopes as a quick check, not evidence for the whole change.
pub fn select_review_tests(
    top: &Path,
    at: At<'_>,
    files: &[String],
) -> Result<Option<ReviewTests>, PackError> {
    let test = test_config(top, at)?;
    let Some(test) = test else {
        return Ok(None);
    };
    let mut files: Vec<&String> = files
        .iter()
        .filter(|file| !adlc_signals::ignored(file))
        .collect();
    if files.is_empty() {
        return Ok(None);
    }
    if files
        .iter()
        .any(|file| file.as_str() == ".adlc/config.json")
    {
        let runs_tests = match at {
            At::Run(run_dir) => config_change(top, run_dir) == ConfigChange::RunsTests,
            At::Worktree => true,
        };
        if runs_tests {
            return Ok(Some(ReviewTests {
                commands: vec![test.command],
                full: true,
            }));
        }
        files.retain(|file| file.as_str() != ".adlc/config.json");
        if files.is_empty() {
            return Ok(None);
        }
    }
    let changed: Vec<String> = files.iter().map(|file| (*file).clone()).collect();
    let input = TestSelectionInput {
        changed: &changed,
        frozen: &[],
        affected: &[],
    };
    if !take_ci_only(top, at, &test, &input, &mut files).is_empty() && files.is_empty() {
        return Ok(None);
    }
    let scopes = expand_templates(&test.scopes, &files);
    let covers =
        |scope: &ScopedCommand, path: &str| adlc_paths::glob::any_match(&scope.paths, path);
    let uncovered: Vec<&str> = files
        .iter()
        .filter(|file| !scopes.iter().any(|scope| covers(scope, file)))
        .map(|file| file.as_str())
        .collect();
    let derived_commands = if uncovered.is_empty() {
        Vec::new()
    } else {
        let base = match at {
            At::Run(run_dir) => crate::changes::base(run_dir).ok(),
            At::Worktree => None,
        };
        let derived = crate::scope_derive::derive_for_uncovered(
            top,
            base.as_deref(),
            &test.command,
            &uncovered,
        );
        if !derived.remaining.is_empty() {
            return Ok(Some(ReviewTests {
                commands: vec![test.command],
                full: true,
            }));
        }
        derived
            .scopes
            .into_iter()
            .map(|scope| scope.command)
            .collect()
    };
    let covering: Vec<usize> = (0..scopes.len())
        .filter(|&index| files.iter().any(|file| covers(&scopes[index], file)))
        .collect();
    let selected = with_dependents(&scopes, covering);
    let mut commands = Vec::new();
    for (index, scope) in scopes.into_iter().enumerate() {
        if selected[index] && !commands.contains(&scope.command) {
            commands.push(scope.command);
        }
    }
    for command in derived_commands {
        if !commands.contains(&command) {
            commands.push(command);
        }
    }
    Ok(Some(ReviewTests {
        commands,
        full: false,
    }))
}

/// Mark `start` and every scope that depends on one of them, transitively. Each scope is
/// visited at most once, so the walk ends after at most one step per scope, even if a
/// cycle got past the config reader.
fn with_dependents(scopes: &[ScopedCommand], start: Vec<usize>) -> Vec<bool> {
    let mut selected = vec![false; scopes.len()];
    let mut pending = start;
    while let Some(index) = pending.pop() {
        if std::mem::replace(&mut selected[index], true) {
            continue;
        }
        pending.extend(
            scopes[index]
                .dependents
                .iter()
                .filter(|&&dependent| !selected[dependent]),
        );
    }
    selected
}

fn test_config(top: &Path, at: At<'_>) -> Result<Option<TestSettings>, PackError> {
    let text = match config_text(top, at) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(None),
        Err(e) => {
            return Err(PackError::new(
                format!(".adlc/config.json: Cannot read the file: {e}."),
                "Set test.command to a nonempty command, such as cargo test --offline, then call done.",
            ));
        }
    };
    parse_test_settings(&text)
}

fn parse_test_settings(text: &str) -> Result<Option<TestSettings>, PackError> {
    let error = |message| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set test.command to a nonempty command, such as cargo test --offline, then call done.",
        )
    };
    let scope_error = |message| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set test.scopes to a list of {paths, command} entries with relative path globs and a nonempty command, then call done.",
        )
    };
    let value: Value =
        serde_json::from_str(text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
    let object = value
        .as_object()
        .ok_or_else(|| error("Expected an object.".into()))?;
    let Some(test) = object.get("test") else {
        return Ok(None);
    };
    let test = test
        .as_object()
        .ok_or_else(|| error("test must be an object.".into()))?;
    for key in test.keys() {
        if ![
            "command",
            "scopes",
            "results",
            "dataFiles",
            "files",
            "budgetSeconds",
            "ownerAfterSeconds",
            "broadTests",
            "ciChecks",
            "selection",
            "gitConfig",
            "broadCommand",
            "knownBaseFailures",
            "onFailure",
            "ciOnlyPaths",
        ]
        .contains(&key.as_str())
        {
            return Err(PackError::new(
                format!(".adlc/config.json: Unknown test.{key}."),
                format!(
                    "Remove test.{key}; test accepts only command, scopes, results, dataFiles, files, budgetSeconds, ownerAfterSeconds, broadTests, ciChecks, ciOnlyPaths, selection, gitConfig, broadCommand, knownBaseFailures and onFailure, then call done."
                ),
            ));
        }
    }
    step_budget_of(test.get("budgetSeconds"))?;
    owner_after_seconds_in(test)?;
    ci_checks_of(test)?;
    let ci_only_paths = ci_only_paths_of(test)?;
    test_selection_of(test)?;
    broad_command_of(test)?;
    let known_base_failures = known_base_failures_of(test)?;
    let _ = on_failure_of(test)?;
    let git_config = git_config_of(test)?;
    let command = match test.get("command") {
        None | Some(Value::Null) if !test.contains_key("scopes") => return Ok(None),
        None | Some(Value::Null) => {
            return Err(error(
                "test.scopes requires a nonempty test.command.".into(),
            ));
        }
        Some(Value::String(command)) if !command.trim().is_empty() => command.clone(),
        _ => {
            return Err(error(
                "test.command must be a nonempty string or null.".into(),
            ));
        }
    };
    let mut scopes = Vec::new();
    let mut names: Vec<Option<String>> = Vec::new();
    let mut dependent_names: Vec<Vec<String>> = Vec::new();
    if let Some(value) = test.get("scopes") {
        let list = value
            .as_array()
            .ok_or_else(|| scope_error("test.scopes must be a list.".into()))?;
        for (index, value) in list.iter().enumerate() {
            let key = format!("test.scopes[{index}]");
            let entry = value
                .as_object()
                .ok_or_else(|| scope_error(format!("{key} must be an object.")))?;
            if !entry.contains_key("paths")
                || !entry.contains_key("command")
                || entry.keys().any(|field| {
                    !["paths", "command", "name", "dependents"].contains(&field.as_str())
                })
            {
                return Err(scope_error(format!(
                    "{key} accepts paths and command, and optionally name and dependents."
                )));
            }
            let name = match entry.get("name") {
                None => None,
                Some(Value::String(name)) if !name.trim().is_empty() => {
                    if names.iter().flatten().any(|known| known == name) {
                        return Err(dependents_error(format!(
                            "{key}.name repeats the scope name `{name}`."
                        )));
                    }
                    Some(name.clone())
                }
                Some(_) => {
                    return Err(dependents_error(format!(
                        "{key}.name must be a nonempty string."
                    )));
                }
            };
            let dependents = match entry.get("dependents") {
                None => Vec::new(),
                Some(Value::Array(list)) => list
                    .iter()
                    .map(|dependent| {
                        dependent
                            .as_str()
                            .filter(|dependent| !dependent.trim().is_empty())
                            .map(str::to_owned)
                            .ok_or_else(|| {
                                dependents_error(format!(
                                    "{key}.dependents must be a list of scope names."
                                ))
                            })
                    })
                    .collect::<Result<_, _>>()?,
                Some(_) => {
                    return Err(dependents_error(format!(
                        "{key}.dependents must be a list of scope names."
                    )));
                }
            };
            names.push(name);
            dependent_names.push(dependents);
            let paths = entry["paths"]
                .as_array()
                .filter(|paths| !paths.is_empty())
                .ok_or_else(|| {
                    scope_error(format!(
                        "{key}.paths must be a nonempty list of relative path globs."
                    ))
                })?;
            let paths = paths
                .iter()
                .map(|path| {
                    let path = path.as_str().ok_or_else(|| {
                        scope_error(format!("{key}.paths must contain relative path globs."))
                    })?;
                    adlc_paths::config::relative_pattern(path)
                        .map_err(|e| scope_error(format!("{key}.paths: {e}")))?;
                    Ok(path.to_owned())
                })
                .collect::<Result<Vec<_>, PackError>>()?;
            let command = entry["command"]
                .as_str()
                .filter(|command| !command.trim().is_empty())
                .ok_or_else(|| scope_error(format!("{key}.command must be a nonempty string.")))?;
            let templated = paths.iter().any(|path| path.contains(SCOPE_NAME));
            if templated {
                check_template(&key, entry, &paths, command)?;
            }
            scopes.push(ScopedCommand {
                paths,
                command: command.to_owned(),
                dependents: Vec::new(),
                templated,
            });
        }
    }
    for (index, dependents) in dependent_names.iter().enumerate() {
        for dependent in dependents {
            let target = names
                .iter()
                .position(|name| name.as_deref() == Some(dependent.as_str()))
                .ok_or_else(|| {
                    dependents_error(format!(
                        "test.scopes[{index}].dependents names `{dependent}`, and no scope has that name."
                    ))
                })?;
            if !scopes[index].dependents.contains(&target) {
                scopes[index].dependents.push(target);
            }
        }
    }
    if let Some(cycle) = dependents_cycle(&scopes) {
        let path = cycle
            .iter()
            .map(|&index| match &names[index] {
                Some(name) => format!("`{name}`"),
                None => format!("test.scopes[{index}]"),
            })
            .collect::<Vec<_>>()
            .join(" -> ");
        return Err(PackError::new(
            format!(".adlc/config.json: test.scopes dependents form a cycle: {path}."),
            "Remove one name from the dependents in that cycle, then call done.",
        ));
    }
    Ok(Some(TestSettings {
        command,
        scopes,
        git_config,
        known_base_failures,
        ci_only_paths,
    }))
}

/// Check a templated `test.scopes` entry (contract §11.1, "Templated scopes"): each path
/// holds [`SCOPE_NAME`] once, as a whole segment with no `**` before it, so that it captures
/// one segment of a changed file; the command uses the value; the entry has no name and no
/// dependents.
fn check_template(
    key: &str,
    entry: &serde_json::Map<String, Value>,
    paths: &[String],
    command: &str,
) -> Result<(), PackError> {
    let error = |message: String| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            format!(
                "Write {SCOPE_NAME} once in each path of {key}, as a whole path segment with no `**` before it, and use {SCOPE_NAME} in its command, such as {{\"paths\":[\"components/{SCOPE_NAME}/**\"],\"command\":\"bundle exec rspec components/{SCOPE_NAME}/spec\"}}; or remove {SCOPE_NAME}, then call done."
            ),
        )
    };
    for path in paths {
        let parts: Vec<&str> = path.split('/').collect();
        let at = parts.iter().position(|part| *part == SCOPE_NAME);
        let valid = path.matches(SCOPE_NAME).count() == 1
            && at.is_some_and(|at| !parts[..at].iter().any(|part| part.contains("**")));
        if !valid {
            return Err(error(format!(
                "{key}.paths: `{path}` must hold {SCOPE_NAME} once, as a whole path segment with no `**` before it."
            )));
        }
    }
    if !command.contains(SCOPE_NAME) {
        return Err(error(format!(
            "{key}.command must use {SCOPE_NAME}, because its paths capture it."
        )));
    }
    if entry.contains_key("name") || entry.contains_key("dependents") {
        return Err(error(format!(
            "{key} has {SCOPE_NAME} in its paths, so it cannot have name or dependents."
        )));
    }
    Ok(())
}

/// The most globs that `test.ciOnlyPaths` may hold.
const CI_ONLY_PATHS: usize = 64;

/// `test.ciOnlyPaths`: globs of changed files that CI tests, so that they select no local
/// test command (contract §11.1, "Broad tests in CI"). Accepted only with `test.broadTests`
/// set to `"ci"` and `test.ciChecks`. Absent means none.
fn ci_only_paths_of(test: &serde_json::Map<String, Value>) -> Result<Vec<String>, PackError> {
    let Some(value) = test.get("ciOnlyPaths") else {
        return Ok(Vec::new());
    };
    let error = |message: String| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            format!(
                "Set test.ciOnlyPaths to a list of 1 to {CI_ONLY_PATHS} relative path globs that CI tests, such as [\".github/**\"], with test.broadTests \"ci\" and test.ciChecks; or remove test.ciOnlyPaths, then call done."
            ),
        )
    };
    if ci_checks_of(test)?.is_none() {
        return Err(error(
            "test.ciOnlyPaths needs test.broadTests set to \"ci\" and test.ciChecks.".into(),
        ));
    }
    let list = value
        .as_array()
        .filter(|list| (1..=CI_ONLY_PATHS).contains(&list.len()))
        .ok_or_else(|| {
            error(format!(
                "test.ciOnlyPaths must be a list of 1 to {CI_ONLY_PATHS} relative path globs."
            ))
        })?;
    list.iter()
        .map(|glob| {
            let glob = glob.as_str().ok_or_else(|| {
                error("test.ciOnlyPaths must contain relative path globs.".into())
            })?;
            adlc_paths::config::relative_pattern(glob)
                .map_err(|e| error(format!("test.ciOnlyPaths: {e}")))?;
            Ok(glob.to_owned())
        })
        .collect()
}

fn known_base_failures_of(
    test: &serde_json::Map<String, Value>,
) -> Result<KnownBaseFailuresSetting, PackError> {
    let error = |message: String| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set test.knownBaseFailures to \"warn\" or \"ask\", or remove it for the default of \"warn\", then call done.",
        )
    };
    match test.get("knownBaseFailures") {
        None => Ok(KnownBaseFailuresSetting::Warn),
        Some(Value::String(value)) if value == "warn" => Ok(KnownBaseFailuresSetting::Warn),
        Some(Value::String(value)) if value == "ask" => Ok(KnownBaseFailuresSetting::Ask),
        Some(Value::String(value)) => Err(error(format!("test.knownBaseFailures is \"{value}\"."))),
        Some(value) => Err(error(format!("test.knownBaseFailures is {value}."))),
    }
}

/// Parse `test.onFailure` and check it against `test.knownBaseFailures`. `"warn"` means
/// `flag` and `"ask"` means `ask`; setting both keys to different meanings is refused.
fn on_failure_of(test: &serde_json::Map<String, Value>) -> Result<OnFailureSetting, PackError> {
    let parse = |value: &Value| match value {
        Value::String(value) if value == "flag" => Some(OnFailureSetting::Flag),
        Value::String(value) if value == "ask" => Some(OnFailureSetting::Ask),
        _ => None,
    };
    let error = |message: String| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set test.onFailure to \"flag\" or \"ask\", or remove it for the default of \"flag\", then call done.",
        )
    };
    let on_failure = match test.get("onFailure") {
        None => None,
        Some(value) => {
            Some(parse(value).ok_or_else(|| error(format!("test.onFailure is {value}.")))?)
        }
    };
    let known = match test.get("knownBaseFailures") {
        None => None,
        Some(Value::String(value)) if value == "warn" => Some(OnFailureSetting::Flag),
        Some(Value::String(value)) if value == "ask" => Some(OnFailureSetting::Ask),
        Some(_) => None,
    };
    if let (Some(on_failure), Some(known)) = (on_failure, known)
        && on_failure != known
    {
        return Err(PackError::new(
            format!(
                ".adlc/config.json: test.onFailure is \"{}\" and test.knownBaseFailures is \"{}\", so the two settings disagree.",
                on_failure.id(),
                if known == OnFailureSetting::Ask {
                    "ask"
                } else {
                    "warn"
                }
            ),
            "Set both keys to the same setting: test.onFailure \"flag\" with test.knownBaseFailures \"warn\", or test.onFailure \"ask\" with test.knownBaseFailures \"ask\"; or remove one of them, then call done.",
        ));
    }
    Ok(on_failure.or(known).unwrap_or_default())
}

fn broad_command_of(
    test: &serde_json::Map<String, Value>,
) -> Result<adlc_paths::config::BroadTestCommand, PackError> {
    let error = |message: &str| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set test.broadCommand to \"skip\", \"warn\" or \"allow\", or remove it, then call done.",
        )
    };
    match test.get("broadCommand") {
        None | Some(Value::Null) => Ok(adlc_paths::config::BroadTestCommand::Skip),
        Some(Value::String(value)) => adlc_paths::config::BroadTestCommand::parse(value)
            .ok_or_else(|| error(&format!("test.broadCommand is \"{value}\"."))),
        Some(value) => Err(error(&format!("test.broadCommand is {value}."))),
    }
}

fn git_config_of(test: &serde_json::Map<String, Value>) -> Result<GitConfig, PackError> {
    let error = |message: String| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set `test.gitConfig` to `isolated` or `user`, or remove it, then call done.",
        )
    };
    match test.get("gitConfig") {
        None | Some(Value::Null) => Ok(GitConfig::Isolated),
        Some(Value::String(value)) if value == "isolated" => Ok(GitConfig::Isolated),
        Some(Value::String(value)) if value == "user" => Ok(GitConfig::User),
        Some(value) => Err(error(format!(
            "test.gitConfig is {value}, not `isolated` or `user`."
        ))),
    }
}

fn dependents_error(message: String) -> PackError {
    PackError::new(
        format!(".adlc/config.json: {message}"),
        "Give each test.scopes entry a unique nonempty name, and list in dependents only the names of other entries, then call done.",
    )
}

/// The first cycle in the dependents graph, as scope indexes that end where they start.
fn dependents_cycle(scopes: &[ScopedCommand]) -> Option<Vec<usize>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        New,
        Open,
        Done,
    }
    fn visit(
        scopes: &[ScopedCommand],
        index: usize,
        marks: &mut [Mark],
        path: &mut Vec<usize>,
    ) -> Option<Vec<usize>> {
        marks[index] = Mark::Open;
        path.push(index);
        for &next in &scopes[index].dependents {
            match marks[next] {
                Mark::Open => {
                    let start = path.iter().position(|&seen| seen == next).unwrap_or(0);
                    let mut cycle = path[start..].to_vec();
                    cycle.push(next);
                    return Some(cycle);
                }
                Mark::New => {
                    if let Some(cycle) = visit(scopes, next, marks, path) {
                        return Some(cycle);
                    }
                }
                Mark::Done => {}
            }
        }
        path.pop();
        marks[index] = Mark::Done;
        None
    }
    let mut marks = vec![Mark::New; scopes.len()];
    (0..scopes.len()).find_map(|index| {
        (marks[index] == Mark::New)
            .then(|| visit(scopes, index, &mut marks, &mut Vec::new()))
            .flatten()
    })
}

/// The most mutant workers that `mutation.workers` may ask for.
pub const MUTATION_WORKERS_MAX: u64 = 8;

/// `mutation.workers` in the text of a `.adlc/config.json`: how many workers may run
/// mutants of a pack that allows it. Absent means 1, which keeps every mutant on the
/// sequential path. `"auto"` means [`auto_workers`] of the cores that this process may use.
pub fn mutation_workers_from(text: &str) -> Result<usize, PackError> {
    let error = |message: String| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            format!(
                "Set mutation.workers to an integer from 1 to {MUTATION_WORKERS_MAX} or to \"auto\", or remove it, then call done."
            ),
        )
    };
    let config: Value =
        serde_json::from_str(text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
    match config.get("mutation").map(|section| section.get("workers")) {
        None | Some(None) => Ok(1),
        Some(Some(Value::String(auto))) if auto == "auto" => Ok(auto_workers(cores())),
        Some(Some(value)) => value
            .as_u64()
            .filter(|workers| (1..=MUTATION_WORKERS_MAX).contains(workers))
            .and_then(|workers| usize::try_from(workers).ok())
            .ok_or_else(|| error(format!("mutation.workers is {value}."))),
    }
}

/// The mutation pause limit in minutes from the run base. Absent means two step budgets.
pub fn mutation_runaway_minutes(top: &Path, run_dir: &Path) -> Result<Option<u64>, PackError> {
    let base = crate::changes::config_base(run_dir)?;
    let Some(text) =
        crate::team_rules::base_text(top, &base, ".adlc/config.json").map_err(runaway_error)?
    else {
        return Ok(None);
    };
    mutation_runaway_minutes_from(&text)
}

const RUNAWAY_MAX_MINUTES: u64 = 1440;

fn runaway_error(message: String) -> PackError {
    PackError::new(
        message,
        format!(
            "Set mutation.runawayMinutes in .adlc/config.json on the default branch to a whole number from 0 to {RUNAWAY_MAX_MINUTES}, or remove it for the default of two step budgets."
        ),
    )
}

/// `mutation.runawayMinutes` in the text of a `.adlc/config.json`, or `None` when it is not set.
pub fn mutation_runaway_minutes_from(text: &str) -> Result<Option<u64>, PackError> {
    let config: Value = serde_json::from_str(text)
        .map_err(|e| runaway_error(format!(".adlc/config.json: Invalid JSON: {e}.")))?;
    config
        .get("mutation")
        .and_then(|section| section.get("runawayMinutes"))
        .map(|value| {
            value
                .as_u64()
                .filter(|minutes| *minutes <= RUNAWAY_MAX_MINUTES)
                .ok_or_else(|| {
                    runaway_error(format!(
                        ".adlc/config.json: mutation.runawayMinutes is {value}."
                    ))
                })
        })
        .transpose()
}

/// `mutation.mode` of a repository config, or `None` when it is not set.
pub fn mutation_mode(config: &Value) -> Result<Option<MutationMode>, String> {
    let Some(value) = config.get("mutation").and_then(|m| m.get("mode")) else {
        return Ok(None);
    };
    value
        .as_str()
        .and_then(MutationMode::parse)
        .map(Some)
        .ok_or_else(|| {
            format!(
                "Invalid mutation.mode: {value}. Use \"off\" or \"on\" in .adlc/config.json, or remove it for off, and retry."
            )
        })
}

/// `testFirst.mode` of a repository config, or `None` when it is not set.
pub fn test_first_mode(config: &Value) -> Result<Option<TestFirstMode>, String> {
    let Some(section) = config.get("testFirst") else {
        return Ok(None);
    };
    // A section that is not an object is invalid, never unset: the gate reads it too.
    if !section.is_object() {
        return Err(format!(
            "Invalid testFirst: {section}. Use an object such as {{\"mode\":\"off\"}} in .adlc/config.json, or remove it, and retry."
        ));
    }
    let Some(value) = section.get("mode") else {
        return Ok(None);
    };
    value
        .as_str()
        .and_then(TestFirstMode::parse)
        .map(Some)
        .ok_or_else(|| {
            format!(
                "Invalid testFirst.mode: {value}. Use \"on\" or \"off\" in .adlc/config.json, or remove it for on, and retry."
            )
        })
}

/// The cores that this process may use. The standard library reads the CPU affinity and,
/// on Linux, the CPU quota of the process's cgroup.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

/// The workers for `cores` cores: half of them, from 1 to the most that the setting allows.
/// The other half is headroom for the threads of each test run and for the programs that
/// tests start.
pub fn auto_workers(cores: usize) -> usize {
    (cores / 2).clamp(1, MUTATION_WORKERS_MAX as usize)
}

/// The least and the most seconds that `test.budgetSeconds` may set.
pub const STEP_BUDGET_SECONDS: std::ops::RangeInclusive<u64> = 300..=3600;

/// `test.budgetSeconds` in the text of a `.adlc/config.json`: the step budget that the
/// commands of one step check share. Absent means [`crate::steps::STEP_BUDGET`].
pub fn step_budget_from(text: &str) -> Result<std::time::Duration, PackError> {
    let config: Value = serde_json::from_str(text)
        .map_err(|e| step_budget_error(format!(".adlc/config.json: Invalid JSON: {e}.")))?;
    step_budget_of(
        config
            .get("test")
            .and_then(|test| test.get("budgetSeconds")),
    )
}

/// The step budget of the config at the commit `base`, or of the file in the working tree
/// when `base` is `None`. A missing config means the default.
pub fn step_budget(top: &Path, base: Option<&str>) -> Result<std::time::Duration, PackError> {
    let text = match base {
        Some(base) => {
            crate::team_rules::base_text(top, base, ".adlc/config.json").map_err(|message| {
                PackError::new(
                    message,
                    "Check that the run base commit is in the repository, then call done again.",
                )
            })?
        }
        None => config_text(top, At::Worktree).map_err(|e| {
            step_budget_error(format!(".adlc/config.json: Cannot read the file: {e}."))
        })?,
    };
    text.map_or(Ok(crate::steps::STEP_BUDGET), |text| {
        step_budget_from(&text)
    })
}

/// The least and the most seconds that `test.ownerAfterSeconds` may set.
pub const OWNER_AFTER_SECONDS: std::ops::RangeInclusive<u64> = 0..=7200;

/// `test.ownerAfterSeconds` in the text of a `.adlc/config.json`: the time that failed
/// `build` checks may add up to before ADLC asks the owner. Absent means the step budget.
pub fn owner_after_seconds_from(text: &str) -> Result<std::time::Duration, PackError> {
    let config: Value = serde_json::from_str(text)
        .map_err(|e| owner_after_error(format!(".adlc/config.json: Invalid JSON: {e}.")))?;
    let test = config.get("test").and_then(Value::as_object);
    if let Some(seconds) = test.map(owner_after_seconds_in).transpose()?.flatten() {
        return Ok(seconds);
    }
    step_budget_of(test.and_then(|test| test.get("budgetSeconds")))
}

/// The owner wait of the config at the commit `base`, or of the file in the working tree
/// when `base` is `None`. A missing config means the default.
pub fn owner_after_seconds(
    top: &Path,
    base: Option<&str>,
) -> Result<std::time::Duration, PackError> {
    let text = match base {
        Some(base) => {
            crate::team_rules::base_text(top, base, ".adlc/config.json").map_err(|message| {
                PackError::new(
                    message,
                    "Check that the run base commit is in the repository, then call done again.",
                )
            })?
        }
        None => config_text(top, At::Worktree).map_err(|e| {
            owner_after_error(format!(".adlc/config.json: Cannot read the file: {e}."))
        })?,
    };
    text.map_or(Ok(crate::steps::STEP_BUDGET), |text| {
        owner_after_seconds_from(&text)
    })
}

fn owner_after_seconds_in(
    test: &serde_json::Map<String, Value>,
) -> Result<Option<std::time::Duration>, PackError> {
    let Some(value) = test.get("ownerAfterSeconds") else {
        return Ok(None);
    };
    value
        .as_u64()
        .filter(|seconds| OWNER_AFTER_SECONDS.contains(seconds))
        .map(|seconds| Some(std::time::Duration::from_secs(seconds)))
        .ok_or_else(|| {
            owner_after_error(format!(
                ".adlc/config.json: test.ownerAfterSeconds is {value}."
            ))
        })
}

fn owner_after_error(message: String) -> PackError {
    PackError::new(
        message,
        format!(
            "Set test.ownerAfterSeconds to a whole number of seconds from {} to {}, or remove it for the default of the step budget, then call done.",
            OWNER_AFTER_SECONDS.start(),
            OWNER_AFTER_SECONDS.end()
        ),
    )
}

/// The CI checks that verify the broad tests, when `test.broadTests` is `ci` (contract
/// §11, "Broad tests in CI"). `None` when the broad tests run locally, the default.
pub fn ci_checks_from(text: &str) -> Result<Option<Vec<String>>, PackError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| ci_checks_error(format!(".adlc/config.json: Invalid JSON: {e}.")))?;
    match value.get("test").and_then(Value::as_object) {
        Some(test) => ci_checks_of(test),
        None => Ok(None),
    }
}

/// [`ci_checks_from`] for the config at `at`. A missing file runs the broad tests locally.
pub fn ci_checks(top: &Path, at: At<'_>) -> Result<Option<Vec<String>>, PackError> {
    match config_text(top, at) {
        Ok(Some(text)) => ci_checks_from(&text),
        Ok(None) => Ok(None),
        Err(e) => Err(ci_checks_error(format!(
            ".adlc/config.json: Cannot read the file: {e}."
        ))),
    }
}

/// Longest CI check name. GitHub limits a check run name to 255 bytes.
const CI_CHECK_NAME_BYTES: usize = 255;
/// Most CI checks that `test.ciChecks` can name.
const CI_CHECKS: usize = 16;

fn ci_checks_of(test: &serde_json::Map<String, Value>) -> Result<Option<Vec<String>>, PackError> {
    let ci = match test.get("broadTests") {
        None => false,
        Some(Value::String(mode)) if mode == "local" => false,
        Some(Value::String(mode)) if mode == "ci" => true,
        Some(value) => {
            return Err(ci_checks_error(format!(
                ".adlc/config.json: test.broadTests is {value}."
            )));
        }
    };
    let Some(list) = test.get("ciChecks") else {
        return if ci {
            Err(ci_checks_error(
                ".adlc/config.json: test.broadTests is \"ci\", and test.ciChecks is missing."
                    .into(),
            ))
        } else {
            Ok(None)
        };
    };
    if !ci {
        return Err(ci_checks_error(
            ".adlc/config.json: test.ciChecks needs test.broadTests set to \"ci\".".into(),
        ));
    }
    let invalid = || {
        ci_checks_error(format!(
            ".adlc/config.json: test.ciChecks must be a list of 1 to {CI_CHECKS} different CI check names."
        ))
    };
    let list = list
        .as_array()
        .filter(|list| (1..=CI_CHECKS).contains(&list.len()))
        .ok_or_else(invalid)?;
    let mut names: Vec<String> = Vec::new();
    for name in list {
        let name = name
            .as_str()
            .filter(|name| {
                !name.trim().is_empty()
                    && name.len() <= CI_CHECK_NAME_BYTES
                    && !name.chars().any(char::is_control)
            })
            .ok_or_else(invalid)?;
        if names.iter().any(|known| known == name) {
            return Err(invalid());
        }
        names.push(name.to_owned());
    }
    Ok(Some(names))
}

fn ci_checks_error(message: String) -> PackError {
    PackError::new(
        message,
        format!(
            "Set test.broadTests to \"ci\" and test.ciChecks to a list of 1 to {CI_CHECKS} CI check names, such as [\"tests (ubuntu-latest)\"], or remove both to run the broad tests locally, then call done."
        ),
    )
}

fn step_budget_of(value: Option<&Value>) -> Result<std::time::Duration, PackError> {
    match value {
        None => Ok(crate::steps::STEP_BUDGET),
        Some(value) => value
            .as_u64()
            .filter(|seconds| STEP_BUDGET_SECONDS.contains(seconds))
            .map(std::time::Duration::from_secs)
            .ok_or_else(|| {
                step_budget_error(format!(".adlc/config.json: test.budgetSeconds is {value}."))
            }),
    }
}

fn step_budget_error(message: String) -> PackError {
    PackError::new(
        message,
        format!(
            "Set test.budgetSeconds to a whole number of seconds from {} to {}, or remove it for the default of {} s, then call done.",
            STEP_BUDGET_SECONDS.start(),
            STEP_BUDGET_SECONDS.end(),
            crate::steps::STEP_BUDGET.as_secs()
        ),
    )
}
