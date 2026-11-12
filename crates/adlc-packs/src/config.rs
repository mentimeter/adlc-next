//! Repository commands; other settings have other readers.
use crate::PackError;
use serde_json::Value;
use std::path::Path;

pub fn static_checks(
    top: &Path,
    packs: &[crate::manifest::Pack],
) -> Result<std::collections::BTreeMap<String, String>, PackError> {
    let error = |message: String| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set staticChecks to an object mapping known pack/check-id names to nonempty commands, then call done.",
        )
    };
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(error(format!("Cannot read the file: {e}."))),
    };
    let value: Value =
        serde_json::from_str(&text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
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
    let error = |message| {
        PackError::new(
            format!(".adlc/config.json: {message}"),
            "Set test.command to a nonempty command, such as cargo test --offline, then call done.",
        )
    };
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(error(format!("Cannot read the file: {e}."))),
    };
    let value: Value =
        serde_json::from_str(&text).map_err(|e| error(format!("Invalid JSON: {e}.")))?;
    let object = value
        .as_object()
        .ok_or_else(|| error("Expected an object.".into()))?;
    let Some(test) = object.get("test") else {
        return Ok(None);
    };
    let test = test
        .as_object()
        .ok_or_else(|| error("test must be an object.".into()))?;
    match test.get("command") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(command)) if !command.trim().is_empty() => Ok(Some(command.clone())),
        _ => Err(error(
            "test.command must be a nonempty string or null.".into(),
        )),
    }
}
