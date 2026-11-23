//! Repository commands; other settings have other readers.
use crate::PackError;
use serde_json::Value;
use std::path::Path;

pub const MISSING_TEST_COMMAND: &str = "The repository has no test.command.";

pub fn static_checks(
    top: &Path,
    packs: &[crate::manifest::Pack],
) -> Result<std::collections::BTreeMap<String, String>, PackError> {
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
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

pub fn test_command(top: &Path) -> Result<Option<String>, PackError> {
    Ok(test_config(top)?.map(|test| test.command))
}

pub fn test_commands(top: &Path) -> Result<Vec<String>, PackError> {
    Ok(commands(test_config(top)?))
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
    match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) if serde_json::from_str::<serde_json::Value>(&text).is_err() => Ok(()),
        Ok(text) => check_test_settings(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(PackError::new(
            format!(".adlc/config.json: Cannot read the file: {e}."),
            "Make .adlc/config.json readable, then call done.",
        )),
    }
}

struct ScopedCommand {
    paths: Vec<String>,
    command: String,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedTest {
    /// `test.command`, or the command of the first selected entry.
    pub command: String,
    /// The paths of the first selected entry. `None` when `test.command` runs.
    pub paths: Option<Vec<String>>,
    /// Further selected entries, in config order. Empty unless several entries cover the change.
    pub more: Vec<SelectedScope>,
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
    /// `{"scopes":[{"command","paths"},…]}` for several.
    pub fn scope_evidence(&self) -> Option<Value> {
        let paths = self.paths.as_ref()?;
        let first = serde_json::json!({"command":self.command,"paths":paths});
        if self.more.is_empty() {
            return Some(first);
        }
        let mut scopes = vec![first];
        scopes.extend(
            self.more
                .iter()
                .map(|scope| serde_json::json!({"command":scope.command,"paths":scope.paths})),
        );
        Some(serde_json::json!({"scopes":scopes}))
    }
}

/// Select test commands for the change, excluding run data. One entry that covers every
/// file runs alone. When no entry covers every file but each file has a covering entry,
/// entries are picked greedily: each pick covers the most files not yet covered, and the
/// earlier entry wins a tie. The picks run in config order. Every other case runs
/// `test.command`.
pub fn select_test_command(
    top: &Path,
    files: &[String],
) -> Result<Option<SelectedTest>, PackError> {
    let Some(test) = test_config(top)? else {
        return Ok(None);
    };
    let files: Vec<_> = files
        .iter()
        .filter(|file| !adlc_signals::ignored(file))
        .collect();
    let config_changed = files
        .iter()
        .any(|file| file.as_str() == ".adlc/config.json");
    let full = || SelectedTest {
        command: test.command.clone(),
        paths: None,
        more: Vec::new(),
    };
    if config_changed || files.is_empty() {
        return Ok(Some(full()));
    }
    let covers =
        |scope: &ScopedCommand, file: &str| adlc_paths::glob::any_match(&scope.paths, file);
    let mut covering = test
        .scopes
        .iter()
        .enumerate()
        .filter(|(_, scope)| files.iter().all(|file| covers(scope, file)));
    let picked = match (covering.next(), covering.next()) {
        (Some((index, _)), None) => vec![index],
        (Some(_), Some(_)) => return Ok(Some(full())),
        (None, _) => {
            if !files
                .iter()
                .all(|file| test.scopes.iter().any(|scope| covers(scope, file)))
            {
                return Ok(Some(full()));
            }
            let mut uncovered = files.clone();
            let mut picked = Vec::new();
            while !uncovered.is_empty() {
                let mut best: Option<(usize, usize)> = None;
                for (index, scope) in test.scopes.iter().enumerate() {
                    if picked.contains(&index) {
                        continue;
                    }
                    let count = uncovered.iter().filter(|file| covers(scope, file)).count();
                    if count > best.map_or(0, |(_, most)| most) {
                        best = Some((index, count));
                    }
                }
                let (index, _) = best.expect("every file has a covering entry");
                uncovered.retain(|file| !covers(&test.scopes[index], file));
                picked.push(index);
            }
            picked.sort_unstable();
            picked
        }
    };
    let mut scopes = picked.into_iter().map(|index| SelectedScope {
        command: test.scopes[index].command.clone(),
        paths: test.scopes[index].paths.clone(),
    });
    let first = scopes.next().expect("one selected entry");
    Ok(Some(SelectedTest {
        command: first.command,
        paths: Some(first.paths),
        more: scopes.collect(),
    }))
}

pub struct ReviewTests {
    pub commands: Vec<String>,
    pub full: bool,
}

/// Review uses scopes as a quick check, not evidence for the whole change.
pub fn select_review_tests(
    top: &Path,
    frozen_run: Option<&Path>,
    files: &[String],
) -> Result<Option<ReviewTests>, PackError> {
    let test = if let Some(run_dir) = frozen_run {
        let error = || {
            PackError::new(
                "The review test config does not match the frozen .adlc/config.json.",
                "Restore the frozen config and call done.",
            )
        };
        let bytes = crate::freeze::Frozen::load(run_dir)?
            .and_then(|frozen| frozen.read_matching(top, ".adlc/config.json"))
            .ok_or_else(error)?;
        parse_test_settings(std::str::from_utf8(&bytes).map_err(|_| error())?)?
    } else {
        test_config(top)?
    };
    let Some(test) = test else {
        return Ok(None);
    };
    let files: Vec<_> = files
        .iter()
        .filter(|file| !adlc_signals::ignored(file))
        .collect();
    if files.is_empty() {
        return Ok(None);
    }
    let covers =
        |scope: &ScopedCommand, path: &str| adlc_paths::glob::any_match(&scope.paths, path);
    if files.iter().any(|file| {
        file.as_str() == ".adlc/config.json" || !test.scopes.iter().any(|scope| covers(scope, file))
    }) {
        return Ok(Some(ReviewTests {
            commands: vec![test.command],
            full: true,
        }));
    }
    let mut commands = Vec::new();
    for scope in test.scopes {
        if files.iter().any(|file| covers(&scope, file)) && !commands.contains(&scope.command) {
            commands.push(scope.command);
        }
    }
    Ok(Some(ReviewTests {
        commands,
        full: false,
    }))
}

fn test_config(top: &Path) -> Result<Option<TestSettings>, PackError> {
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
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
        if !["command", "scopes"].contains(&key.as_str()) {
            return Err(PackError::new(
                format!(".adlc/config.json: Unknown test.{key}."),
                format!("Remove test.{key}; test accepts only command and scopes, then call done."),
            ));
        }
    }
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
    if let Some(value) = test.get("scopes") {
        let list = value
            .as_array()
            .ok_or_else(|| scope_error("test.scopes must be a list.".into()))?;
        for (index, value) in list.iter().enumerate() {
            let key = format!("test.scopes[{index}]");
            let entry = value
                .as_object()
                .ok_or_else(|| scope_error(format!("{key} must be an object.")))?;
            if entry.len() != 2 || !entry.contains_key("paths") || !entry.contains_key("command") {
                return Err(scope_error(format!(
                    "{key} accepts exactly paths and command."
                )));
            }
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
            });
        }
    }
    Ok(Some(TestSettings { command, scopes }))
}
