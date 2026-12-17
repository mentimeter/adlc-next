//! Repository commands; other settings have other readers.
use crate::PackError;
use serde_json::Value;
use std::path::Path;

pub const MISSING_TEST_COMMAND: &str = "The repository has no test.command.";

/// Where a reader takes `.adlc/config.json` from.
#[derive(Debug, Clone, Copy)]
pub enum At<'a> {
    /// The file in the working tree, as `doctor` and the planning steps read it.
    Worktree,
    /// The run's config (contract §6, "The run's config"): the file at the run base, whose
    /// run folder this is. When that file has no test command, the file committed at HEAD
    /// counts instead, so a test command that an older run repaired at `test-first` counts.
    Run(&'a Path),
}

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
            let base =
                crate::changes::base(run_dir).map_err(|e| std::io::Error::other(e.message))?;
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
                    "test.results.{id} must be \"junit\", \"tap\" or \"libtest-json\", the formats the core reads."
                )));
            }
        }
    }
    Ok(formats)
}

pub fn test_command(top: &Path, at: At<'_>) -> Result<Option<String>, PackError> {
    Ok(test_config(top, at)?.map(|test| test.command))
}

/// The paths of each `test.scopes` entry. Empty without a test config.
pub fn test_scope_paths(top: &Path, at: At<'_>) -> Result<Vec<Vec<String>>, PackError> {
    Ok(test_config(top, at)?
        .map(|test| test.scopes.into_iter().map(|scope| scope.paths).collect())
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
    if let Ok(packs) = crate::manifest::builtin() {
        test_results_from(text, packs)?;
    }
    crate::test_data::TestData::from_config(Some(text))?;
    let Some(test) = parse_test_settings(text)? else {
        return Ok(());
    };
    check("test.command", &test.command)?;
    for (index, scope) in test.scopes.iter().enumerate() {
        check(&format!("test.scopes[{index}].command"), &scope.command)?;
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

/// The run file holding scopes that the owner approved for this run.
pub const APPROVED_SCOPES_FILE: &str = "approved-scopes.json";
const APPROVED_SCOPES_SCHEMA: &str = "adlc.approved-scopes/1";

/// One owner-approved scope entry for the current run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedScope {
    pub paths: Vec<String>,
    pub command: String,
    pub name: Option<String>,
    pub dependents: Vec<String>,
}

/// Core-owned overlay of owner-approved test scopes for one run (`approved-scopes.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedScopes {
    /// Approved scope entries overlaid onto base `TestSettings` for this run.
    pub scopes: Vec<ApprovedScope>,
    /// Optional SHA-256 hex digest of `.adlc/config.json` when the owner approved a specific
    /// `.adlc/config.json` edit containing these scopes.
    pub config_sha256: Option<String>,
}

/// Write owner-approved scopes for this run to `run_dir/approved-scopes.json`.
pub fn write_approved_scopes(run_dir: &Path, approved: &ApprovedScopes) -> Result<(), PackError> {
    validate_approved_scopes(approved)?;
    let scopes: Vec<Value> = approved
        .scopes
        .iter()
        .map(|scope| {
            let mut obj = serde_json::Map::new();
            obj.insert("paths".into(), serde_json::json!(scope.paths));
            obj.insert("command".into(), serde_json::json!(scope.command));
            if let Some(name) = &scope.name {
                obj.insert("name".into(), serde_json::json!(name));
            }
            if !scope.dependents.is_empty() {
                obj.insert("dependents".into(), serde_json::json!(scope.dependents));
            }
            Value::Object(obj)
        })
        .collect();
    let mut root = serde_json::Map::new();
    root.insert("schema".into(), serde_json::json!(APPROVED_SCOPES_SCHEMA));
    root.insert("scopes".into(), Value::Array(scopes));
    if let Some(sha) = &approved.config_sha256 {
        root.insert("configSha256".into(), serde_json::json!(sha));
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(root)).map_err(|e| {
        PackError::new(
            format!("Cannot encode {APPROVED_SCOPES_FILE}: {e}."),
            "Retry approving scopes, then call done.",
        )
    })?;
    std::fs::write(run_dir.join(APPROVED_SCOPES_FILE), bytes).map_err(|e| {
        PackError::new(
            format!("Cannot write {APPROVED_SCOPES_FILE}: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}

/// Read owner-approved scopes for this run from `run_dir/approved-scopes.json`, or `None` when
/// no overlay exists.
pub fn read_approved_scopes(run_dir: &Path) -> Result<Option<ApprovedScopes>, PackError> {
    let text = match adlc_paths::config::read_regular_to_string(&run_dir.join(APPROVED_SCOPES_FILE))
    {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(PackError::new(
                format!("{APPROVED_SCOPES_FILE}: Cannot read the file: {e}."),
                "Make the run folder readable or restart the run, then call done.",
            ));
        }
    };
    let error = |message: String| {
        PackError::new(
            format!("{APPROVED_SCOPES_FILE}: {message}"),
            "Rewrite or remove approved-scopes.json in the run folder, then call done.",
        )
    };
    let value: Value =
        serde_json::from_str(&text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
    let object = value
        .as_object()
        .ok_or_else(|| error("Expected an object.".into()))?;
    if object.get("schema").and_then(Value::as_str) != Some(APPROVED_SCOPES_SCHEMA) {
        return Err(error(format!("schema must be `{APPROVED_SCOPES_SCHEMA}`.")));
    }
    let scopes_val = object
        .get("scopes")
        .ok_or_else(|| error("Missing scopes list.".into()))?;
    let scopes = parse_approved_scope_list(scopes_val).map_err(|e| error(e.message))?;
    let config_sha256 = match object.get("configSha256") {
        None | Some(Value::Null) => None,
        Some(Value::String(sha)) => Some(sha.clone()),
        Some(_) => return Err(error("configSha256 must be a SHA-256 hex string.".into())),
    };
    let approved = ApprovedScopes {
        scopes,
        config_sha256,
    };
    validate_approved_scopes(&approved)?;
    Ok(Some(approved))
}

fn validate_approved_scopes(approved: &ApprovedScopes) -> Result<(), PackError> {
    let error = |message: String| {
        PackError::new(
            format!("{APPROVED_SCOPES_FILE}: {message}"),
            "Ensure every approved scope has valid relative path globs and a safe command, then call done.",
        )
    };
    if let Some(sha) = &approved.config_sha256
        && !(sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    {
        return Err(error(
            "configSha256 must be 64 lowercase hex digits.".into(),
        ));
    }
    let mut names: Vec<Option<String>> = Vec::new();
    let mut scoped = Vec::new();
    for (index, entry) in approved.scopes.iter().enumerate() {
        let key = format!("scopes[{index}]");
        if entry.paths.is_empty() {
            return Err(error(format!("{key}.paths must be nonempty.")));
        }
        for path in &entry.paths {
            adlc_paths::config::relative_pattern(path)
                .map_err(|e| error(format!("{key}.paths: {e}")))?;
        }
        if entry.command.trim().is_empty() {
            return Err(error(format!("{key}.command must be nonempty.")));
        }
        crate::command::parse(&entry.command)
            .map_err(|e| error(format!("{key}.command: {}", e.message)))?;
        if let Some(name) = &entry.name {
            if name.trim().is_empty() {
                return Err(error(format!("{key}.name must be nonempty.")));
            }
            if names.iter().flatten().any(|known| known == name) {
                return Err(error(format!("{key}.name repeats `{name}`.")));
            }
        }
        names.push(entry.name.clone());
        scoped.push(ScopedCommand {
            paths: entry.paths.clone(),
            command: entry.command.clone(),
            name: entry.name.clone(),
            dependents: Vec::new(),
        });
    }
    for (index, entry) in approved.scopes.iter().enumerate() {
        for dependent in &entry.dependents {
            if dependent.trim().is_empty() {
                return Err(error(format!(
                    "scopes[{index}].dependents must contain nonempty scope names."
                )));
            }
            if let Some(target) = names
                .iter()
                .position(|name| name.as_deref() == Some(dependent.as_str()))
                && !scoped[index].dependents.contains(&target)
            {
                scoped[index].dependents.push(target);
            }
        }
    }
    if dependents_cycle(&scoped).is_some() {
        return Err(error("scopes dependents form a cycle.".into()));
    }
    Ok(())
}

fn parse_approved_scope_list(value: &Value) -> Result<Vec<ApprovedScope>, PackError> {
    let scope_error = |message| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set test.scopes to a list of {paths, command} entries with relative path globs and a nonempty command, then call done.",
        )
    };
    let list = value
        .as_array()
        .ok_or_else(|| scope_error("test.scopes must be a list.".into()))?;
    let mut out = Vec::with_capacity(list.len());
    for (index, value) in list.iter().enumerate() {
        let key = format!("test.scopes[{index}]");
        let entry = value
            .as_object()
            .ok_or_else(|| scope_error(format!("{key} must be an object.")))?;
        if !entry.contains_key("paths")
            || !entry.contains_key("command")
            || entry
                .keys()
                .any(|field| !["paths", "command", "name", "dependents"].contains(&field.as_str()))
        {
            return Err(scope_error(format!(
                "{key} accepts paths and command, and optionally name and dependents."
            )));
        }
        let name = match entry.get("name") {
            None => None,
            Some(Value::String(name)) if !name.trim().is_empty() => Some(name.clone()),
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
        out.push(ApprovedScope {
            paths,
            command: command.to_owned(),
            name,
            dependents,
        });
    }
    Ok(out)
}

fn overlay_approved_scopes(
    test: &mut TestSettings,
    approved: ApprovedScopes,
) -> Result<(), PackError> {
    let mut added_dependents: Vec<(usize, Vec<String>)> = Vec::new();
    for entry in approved.scopes {
        if test
            .scopes
            .iter()
            .any(|existing| existing.paths == entry.paths && existing.command == entry.command)
        {
            continue;
        }
        let name = entry.name.filter(|name| {
            !test
                .scopes
                .iter()
                .any(|existing| existing.name.as_deref() == Some(name.as_str()))
        });
        let index = test.scopes.len();
        test.scopes.push(ScopedCommand {
            paths: entry.paths,
            command: entry.command,
            name,
            dependents: Vec::new(),
        });
        if !entry.dependents.is_empty() {
            added_dependents.push((index, entry.dependents));
        }
    }
    for (index, dependents) in added_dependents {
        for dependent in dependents {
            if let Some(target) = test
                .scopes
                .iter()
                .position(|scope| scope.name.as_deref() == Some(dependent.as_str()))
                && !test.scopes[index].dependents.contains(&target)
            {
                test.scopes[index].dependents.push(target);
            }
        }
    }
    if dependents_cycle(&test.scopes).is_some() {
        return Err(PackError::new(
            format!("{APPROVED_SCOPES_FILE}: approved scopes dependents form a cycle."),
            "Remove the cycle from approved-scopes.json, then call done.",
        ));
    }
    Ok(())
}

/// Whether the working-tree `.adlc/config.json` differs from the run base ONLY by the
/// recorded approved scopes (and/or a `test.command` repair when base had no `test.command`).
fn is_approved_config_change(top: &Path, run_dir: &Path) -> bool {
    use sha2::{Digest, Sha256};

    let Ok(work_text) = adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json"))
    else {
        return false;
    };
    let Ok(approved) = read_approved_scopes(run_dir) else {
        return false;
    };
    if let Some(expected_sha) = approved
        .as_ref()
        .and_then(|app| app.config_sha256.as_deref())
    {
        let actual_sha = adlc_evidence::lower_hex(&Sha256::digest(work_text.as_bytes()));
        if actual_sha != expected_sha {
            return false;
        }
    }
    let Ok(Value::Object(work_obj)) = serde_json::from_str::<Value>(&work_text) else {
        return false;
    };
    let Ok(base) = crate::changes::base(run_dir) else {
        return false;
    };
    let Ok(base_text) = crate::team_rules::base_text(top, &base, ".adlc/config.json") else {
        return false;
    };
    let base_has_command = base_text
        .as_deref()
        .is_some_and(|text| parse_test_settings(text).is_ok_and(|test| test.is_some()));
    let mut base_obj = match &base_text {
        Some(text) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(obj)) => obj,
            _ => return false,
        },
        None => serde_json::Map::new(),
    };

    // Allow a `test.command` repair when the run base had no `test.command`, provided the
    // working value matches the committed HEAD command that `config_text(At::Run)` reads.
    if !base_has_command
        && let Ok(Some(run_text)) = config_text(top, At::Run(run_dir))
        && let Ok(Some(run_settings)) = parse_test_settings(&run_text)
        && work_obj
            .get("test")
            .and_then(|test| test.get("command"))
            .and_then(Value::as_str)
            == Some(run_settings.command.as_str())
    {
        let test_entry = base_obj
            .entry("test".to_owned())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Some(test_obj) = test_entry.as_object_mut() {
            test_obj.insert("command".into(), Value::String(run_settings.command));
        }
    }

    // Allow `test.scopes` to match the recorded approved scopes (either overlaid onto base
    // scopes or as the exact approved scope list).
    if let Some(app) = approved.as_ref().filter(|app| !app.scopes.is_empty())
        && let Some(work_scopes_val) = work_obj.get("test").and_then(|test| test.get("scopes"))
        && let Ok(work_scopes) = parse_approved_scope_list(work_scopes_val)
    {
        let base_scopes = base_obj
            .get("test")
            .and_then(|test| test.get("scopes"))
            .and_then(|val| parse_approved_scope_list(val).ok())
            .unwrap_or_default();
        let mut expected_merged = base_scopes;
        for entry in &app.scopes {
            if !expected_merged
                .iter()
                .any(|existing| existing.paths == entry.paths && existing.command == entry.command)
            {
                expected_merged.push(entry.clone());
            }
        }
        if work_scopes == expected_merged || work_scopes == app.scopes {
            let test_entry = base_obj
                .entry("test".to_owned())
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if let Some(test_obj) = test_entry.as_object_mut() {
                test_obj.insert("scopes".into(), work_scopes_val.clone());
            }
        }
    }

    work_obj == base_obj
}

struct ScopedCommand {
    paths: Vec<String>,
    command: String,
    name: Option<String>,
    /// Indexes of the scopes that `dependents` names. Only review reruns read them.
    dependents: Vec<usize>,
}
struct TestSettings {
    command: String,
    scopes: Vec<ScopedCommand>,
}

/// One selected `test.scopes` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedScope {
    pub command: String,
    pub paths: Vec<String>,
    /// Whether this scope was derived by the core rather than configured in `test.scopes`.
    pub derived: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedTest {
    /// `test.command`, or the command of the first selected entry.
    pub command: String,
    /// The paths of the first selected entry. `None` when `test.command` runs.
    pub paths: Option<Vec<String>>,
    /// Further selected entries, in config order. Empty unless several entries cover the change.
    pub more: Vec<SelectedScope>,
    /// The changed files that no entry covers, when that made the step run `test.command`
    /// (rule 7 of "Scoped test commands"). Empty otherwise.
    pub uncovered: Vec<String>,
    /// Whether the first selected entry was derived by the core rather than configured.
    pub derived: bool,
}

impl SelectedTest {
    /// The commands to run, in config order, without repeats. Each command comes with
    /// the paths of every selected entry that names it, or `None` for `test.command`.
    pub fn runs(&self) -> Vec<(&str, Option<Vec<&str>>)> {
        let mut runs: Vec<(&str, Option<Vec<&str>>)> = vec![(
            self.command.as_str(),
            self.paths
                .as_ref()
                .map(|paths| paths.iter().map(String::as_str).collect()),
        )];
        for scope in &self.more {
            let paths = scope.paths.iter().map(String::as_str);
            match runs
                .iter_mut()
                .find(|(command, _)| *command == scope.command)
            {
                Some((_, Some(known))) => known.extend(paths),
                Some((_, None)) => {}
                None => runs.push((scope.command.as_str(), Some(paths.collect()))),
            }
        }
        runs
    }

    /// The commands to run, in config order, without repeats.
    pub fn commands(&self) -> Vec<&str> {
        self.runs()
            .into_iter()
            .map(|(command, _)| command)
            .collect()
    }

    /// The commands for a message: one command, or `a && b`.
    pub fn label(&self) -> String {
        self.commands().join(" && ")
    }

    /// Statement evidence: `None` for `test.command`, `{"command","paths"}` for one entry,
    /// `{"scopes":[{"command","paths"},…]}` for several. Core-derived entries carry
    /// `"derived": true`.
    pub fn scope_evidence(&self) -> Option<Value> {
        let entry = |command: &str, paths: &[String], derived: bool| {
            if derived {
                serde_json::json!({"command":command,"paths":paths,"derived":true})
            } else {
                serde_json::json!({"command":command,"paths":paths})
            }
        };
        let paths = self.paths.as_ref()?;
        let first = entry(&self.command, paths, self.derived);
        if self.more.is_empty() {
            return Some(first);
        }
        let mut scopes = vec![first];
        scopes.extend(
            self.more
                .iter()
                .map(|scope| entry(&scope.command, &scope.paths, scope.derived)),
        );
        Some(serde_json::json!({"scopes":scopes}))
    }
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

/// Select test commands for the change, excluding run data. One entry that covers every
/// file runs alone. When no entry covers every file but each file has a covering entry,
/// entries are picked greedily: each pick covers the most files not yet covered, and the
/// earlier entry wins a tie. The picks run in config order. Uncovered files try
/// core-derived workspace scopes and related-test fallbacks before falling back to
/// `test.command`.
pub fn select_test_command(
    top: &Path,
    at: At<'_>,
    files: &[String],
) -> Result<Option<SelectedTest>, PackError> {
    let Some(test) = test_config(top, at)? else {
        return Ok(None);
    };
    let mut files: Vec<&String> = files
        .iter()
        .filter(|file| !adlc_signals::ignored(file))
        .collect();
    let full = || SelectedTest {
        command: test.command.clone(),
        paths: None,
        more: Vec::new(),
        uncovered: Vec::new(),
        derived: false,
    };
    if files
        .iter()
        .any(|file| file.as_str() == ".adlc/config.json")
    {
        let approved = match at {
            At::Run(run_dir) => is_approved_config_change(top, run_dir),
            At::Worktree => false,
        };
        if !approved {
            return Ok(Some(full()));
        }
        files.retain(|file| file.as_str() != ".adlc/config.json");
    }
    if files.is_empty() {
        return Ok(Some(full()));
    }
    let covers =
        |scope: &ScopedCommand, file: &str| adlc_paths::glob::any_match(&scope.paths, file);
    let mut covering = test
        .scopes
        .iter()
        .enumerate()
        .filter(|(_, scope)| files.iter().all(|file| covers(scope, file)));
    let selected_scopes: Vec<SelectedScope> = match (covering.next(), covering.next()) {
        (Some((index, _)), None) => vec![SelectedScope {
            command: test.scopes[index].command.clone(),
            paths: test.scopes[index].paths.clone(),
            derived: false,
        }],
        (Some(_), Some(_)) => return Ok(Some(full())),
        (None, _) => {
            let uncovered: Vec<&str> = files
                .iter()
                .filter(|file| !test.scopes.iter().any(|scope| covers(scope, file)))
                .map(|file| file.as_str())
                .collect();
            if uncovered.is_empty() {
                greedy_cover(&test.scopes, &files)
                    .into_iter()
                    .map(|index| SelectedScope {
                        command: test.scopes[index].command.clone(),
                        paths: test.scopes[index].paths.clone(),
                        derived: false,
                    })
                    .collect()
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
                    return Ok(Some(SelectedTest {
                        uncovered: if test.scopes.is_empty() {
                            Vec::new()
                        } else {
                            derived.remaining
                        },
                        ..full()
                    }));
                }
                let covered_by_config: Vec<&String> = files
                    .iter()
                    .copied()
                    .filter(|file| test.scopes.iter().any(|scope| covers(scope, file)))
                    .collect();
                let mut scopes: Vec<SelectedScope> = if covered_by_config.is_empty() {
                    Vec::new()
                } else {
                    greedy_cover(&test.scopes, &covered_by_config)
                        .into_iter()
                        .map(|index| SelectedScope {
                            command: test.scopes[index].command.clone(),
                            paths: test.scopes[index].paths.clone(),
                            derived: false,
                        })
                        .collect()
                };
                for scope in derived.scopes {
                    scopes.push(SelectedScope {
                        command: scope.command,
                        paths: scope.paths,
                        derived: true,
                    });
                }
                scopes
            }
        }
    };
    let mut scopes = selected_scopes.into_iter();
    let first = scopes.next().expect("one selected entry");
    Ok(Some(SelectedTest {
        command: first.command,
        paths: Some(first.paths),
        more: scopes.collect(),
        uncovered: Vec::new(),
        derived: first.derived,
    }))
}

pub struct ReviewTests {
    pub commands: Vec<String>,
    pub full: bool,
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
        let approved = match at {
            At::Run(run_dir) => is_approved_config_change(top, run_dir),
            At::Worktree => false,
        };
        if !approved {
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
    let covers =
        |scope: &ScopedCommand, path: &str| adlc_paths::glob::any_match(&scope.paths, path);
    let uncovered: Vec<&str> = files
        .iter()
        .filter(|file| !test.scopes.iter().any(|scope| covers(scope, file)))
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
    let covering: Vec<usize> = (0..test.scopes.len())
        .filter(|&index| files.iter().any(|file| covers(&test.scopes[index], file)))
        .collect();
    let selected = with_dependents(&test.scopes, covering);
    let mut commands = Vec::new();
    for (index, scope) in test.scopes.into_iter().enumerate() {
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
    let mut parsed = parse_test_settings(&text)?;
    if let (At::Run(run_dir), Some(settings)) = (at, parsed.as_mut())
        && let Some(approved) = read_approved_scopes(run_dir)?
    {
        overlay_approved_scopes(settings, approved)?;
    }
    Ok(parsed)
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
            "budgetSeconds",
            "broadTests",
            "ciChecks",
        ]
        .contains(&key.as_str())
        {
            return Err(PackError::new(
                format!(".adlc/config.json: Unknown test.{key}."),
                format!(
                    "Remove test.{key}; test accepts only command, scopes, results, dataFiles, budgetSeconds, broadTests and ciChecks, then call done."
                ),
            ));
        }
    }
    step_budget_of(test.get("budgetSeconds"))?;
    ci_checks_of(test)?;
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
            scopes.push(ScopedCommand {
                paths,
                command: command.to_owned(),
                name: names.last().cloned().flatten(),
                dependents: Vec::new(),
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
    Ok(Some(TestSettings { command, scopes }))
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
    const MAX_MINUTES: u64 = 1440;
    let error = |message: String| {
        PackError::new(
            message,
            format!(
                "Set mutation.runawayMinutes in .adlc/config.json at the run base to a whole number from 0 to {MAX_MINUTES}, or remove it for the default of two step budgets."
            ),
        )
    };
    let base = crate::changes::base(run_dir)?;
    let Some(text) =
        crate::team_rules::base_text(top, &base, ".adlc/config.json").map_err(error)?
    else {
        return Ok(None);
    };
    let config: Value = serde_json::from_str(&text)
        .map_err(|e| error(format!(".adlc/config.json: Invalid JSON: {e}.")))?;
    config
        .get("mutation")
        .and_then(|section| section.get("runawayMinutes"))
        .map(|value| {
            value
                .as_u64()
                .filter(|minutes| *minutes <= MAX_MINUTES)
                .ok_or_else(|| {
                    error(format!(
                        ".adlc/config.json: mutation.runawayMinutes is {value}."
                    ))
                })
        })
        .transpose()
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
