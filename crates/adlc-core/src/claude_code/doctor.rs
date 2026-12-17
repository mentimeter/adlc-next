//! Doctor's `claude-code-hooks` line: the settings files that hold hooks, and whether
//! each hook command runs adlc-next.

use super::*;
use serde_json::Value;
use std::path::Path;

/// The Claude Code settings files that can hold hooks, at every level: the user's, the
/// project's, the project's local file, then the managed file of the machine.
pub fn settings_files(
    get: impl Fn(&str) -> Option<String>,
    project: Option<&Path>,
) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let user = get("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            get("HOME")
                .or_else(|| get("USERPROFILE"))
                .filter(|home| !home.is_empty())
                .map(|home| Path::new(&home).join(".claude"))
        });
    if let Some(user) = user {
        files.push(user.join("settings.json"));
    }
    if let Some(project) = project {
        files.push(project.join(".claude/settings.json"));
        files.push(project.join(".claude/settings.local.json"));
    }
    files.push(managed_settings_file());
    files
}

/// The managed settings file that an administrator sets for every Claude Code user of the machine.
pub(super) fn managed_settings_file() -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        "/Library/Application Support/ClaudeCode/managed-settings.json".into()
    } else if cfg!(windows) {
        r"C:\Program Files\ClaudeCode\managed-settings.json".into()
    } else {
        "/etc/claude-code/managed-settings.json".into()
    }
}

/// Splits a hook command into words as a POSIX shell does, and expands `~` and `$NAME`
/// with `var`. Any other shell feature, such as a pipe, a list, a comment, a redirect or a
/// substitution, gives an error: doctor cannot tell what such a command runs.
fn shell_words(command: &str, var: &dyn Fn(&str) -> Option<String>) -> Result<Vec<String>, String> {
    #[derive(PartialEq)]
    enum Quote {
        None,
        Single,
        Double,
    }
    let unsupported = || format!("command `{command}` uses a shell form that doctor cannot check");
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = Quote::None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Quote::Single => match c {
                '\'' => quote = Quote::None,
                _ => word.get_or_insert_with(String::new).push(c),
            },
            Quote::None | Quote::Double => match c {
                '\'' if quote == Quote::None => {
                    word.get_or_insert_with(String::new);
                    quote = Quote::Single;
                }
                '"' => {
                    word.get_or_insert_with(String::new);
                    quote = if quote == Quote::Double {
                        Quote::None
                    } else {
                        Quote::Double
                    };
                }
                '~' if quote == Quote::None
                    && word.is_none()
                    && matches!(chars.peek(), None | Some('/') | Some(' ') | Some('\t')) =>
                {
                    let home = var("HOME").ok_or_else(|| {
                        format!("command `{command}` uses `~`, and HOME is unset")
                    })?;
                    word = Some(home);
                }
                '$' => {
                    let braced = chars.peek() == Some(&'{');
                    if braced {
                        chars.next();
                    }
                    let mut name = String::new();
                    while let Some(&n) = chars.peek() {
                        if n.is_ascii_alphanumeric() || n == '_' {
                            name.push(n);
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    if braced && chars.next() != Some('}') {
                        return Err(unsupported());
                    }
                    if name.is_empty() || name.starts_with(|n: char| n.is_ascii_digit()) {
                        return Err(unsupported());
                    }
                    let value = var(&name).ok_or_else(|| {
                        format!("command `{command}` uses ${name}, which doctor cannot resolve")
                    })?;
                    word.get_or_insert_with(String::new).push_str(&value);
                }
                ' ' | '\t' if quote == Quote::None => words.extend(word.take()),
                '`' | '\\' | '\n' | '\r' => return Err(unsupported()),
                ';' | '|' | '&' | '<' | '>' | '(' | ')' | '#' | '*' | '?' | '['
                    if quote == Quote::None =>
                {
                    return Err(unsupported());
                }
                _ => word.get_or_insert_with(String::new).push(c),
            },
        }
    }
    if quote != Quote::None {
        return Err(unsupported());
    }
    words.extend(word);
    Ok(words)
}

/// The last part of a path, with either kind of separator.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Checks that a hook command runs `event` through `adlc-next hook <event>` or through
/// `node <absolute path>/hook.mjs <event>`, and that the files it names exist. The error says
/// why the hook cannot fire.
fn check_command(
    command: &str,
    event: &str,
    var: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    let words = shell_words(command, var)?;
    let shape = || {
        format!(
            "command `{command}` is not `adlc-next hook {event}` or `node <absolute path>/hook.mjs {event}`"
        )
    };
    let [program, argument, last] = words.as_slice() else {
        return Err(shape());
    };
    if last != event {
        return Err(shape());
    }
    let is_path = |word: &str| word.contains(['/', '\\']);
    match (file_name(program), argument.as_str()) {
        ("adlc-next" | "adlc-next.exe", "hook") => {
            if is_path(program) && !exists(Path::new(program)) {
                return Err(format!("the binary {program} does not exist"));
            }
            Ok(())
        }
        ("node" | "node.exe", script) if file_name(script) == "hook.mjs" => {
            if !Path::new(script).is_absolute() {
                return Err(format!(
                    "the hook file {script} is not an absolute path, so it depends on the folder that Claude Code starts in"
                ));
            }
            if !exists(Path::new(script)) {
                return Err(format!(
                    "the hook file {script} does not exist, so node fails and Claude Code passes every call"
                ));
            }
            node_problem(program, var, exists).map_or(Ok(()), Err)
        }
        _ => Err(shape()),
    }
}

/// Why the hook command cannot start node: a node path that does not exist, or a bare name
/// that no PATH folder holds. Claude Code then passes every call. `None` when node is found, or
/// when the PATH is unknown.
fn node_problem(
    program: &str,
    var: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<String> {
    if program.contains(['/', '\\']) {
        return (!exists(Path::new(program))).then(|| {
            format!("node at {program} does not exist, so the hook cannot run and Claude Code passes every call")
        });
    }
    let path = var("PATH")?;
    let names: &[&str] = if cfg!(windows) {
        &["node.exe", "node"]
    } else {
        &["node"]
    };
    let found = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .any(|dir| names.iter().any(|name| exists(&dir.join(name))));
    (!found).then(|| {
        "no PATH folder holds node, so the hook cannot run and Claude Code passes every call. Install Node and put it on PATH".to_string()
    })
}

/// True when a hook group's matcher selects every call that the event needs: no matcher,
/// an empty one or `*`. For `post-tool-use`, the exact [`POST_TOOL_MATCHER`] also does.
fn matches_all(group: &Value, event: &str) -> bool {
    match &group["matcher"] {
        Value::Null => true,
        Value::String(matcher) => {
            matcher.is_empty()
                || matcher == "*"
                || (event == "post-tool-use" && matcher == POST_TOOL_MATCHER)
        }
        _ => false,
    }
}

/// Why no hook in `settings` runs `event` so that it fires for every call. `None` when one does.
/// The reason is empty when no hook command names adlc-next for the event.
fn event_problem(
    settings: &[&Value],
    claude_event: &str,
    event: &str,
    var: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<String> {
    let mut problem = String::new();
    for settings in settings {
        for group in settings["hooks"][claude_event]
            .as_array()
            .into_iter()
            .flatten()
        {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                let Some(command) = hook["command"].as_str() else {
                    continue;
                };
                if !command.contains("adlc-next") {
                    continue;
                }
                let checked = if hook["type"].as_str() != Some("command") {
                    Err(format!("hook `{command}` is not of type `command`"))
                } else if !matches_all(group, event) {
                    Err(format!(
                        "matcher {} does not match every event, so some calls pass unguarded",
                        group["matcher"]
                    ))
                } else {
                    check_command(command, event, var, exists)
                };
                match checked {
                    Ok(()) => return None,
                    Err(reason) if problem.is_empty() => problem = reason,
                    Err(_) => {}
                }
            }
        }
    }
    Some(problem)
}

/// The `doctor` line for the Claude Code hooks. It says `not installed` when no settings file
/// mentions adlc-next. `files` pairs each settings file with its text, when it could be read. `var`
/// gives the value that a hook command sees for a shell variable, and `exists` tells if a
/// file exists.
pub fn doctor_line(
    files: &[(std::path::PathBuf, Option<String>)],
    var: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<String> {
    let mentioned: Vec<_> = files
        .iter()
        .filter(|(_, text)| text.as_deref().is_some_and(|t| t.contains("adlc-next")))
        .collect();
    if mentioned.is_empty() {
        return Some(
            "claude-code-hooks: not installed. Claude Code runs no adlc-next hook, so nothing is guarded there. Fix: a person runs adlc-next setup claude-code before the Claude Code session starts, then restarts the session".into(),
        );
    }
    let where_ = mentioned
        .iter()
        .map(|(path, _)| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let parsed: Vec<(&std::path::PathBuf, Value)> = files
        .iter()
        .filter_map(|(path, text)| {
            let settings = serde_json::from_str::<Value>(text.as_deref()?).ok()?;
            Some((path, settings))
        })
        .collect();
    // Claude Code runs no hook at all when any level sets disableAllHooks.
    if let Some((path, _)) = parsed
        .iter()
        .find(|(_, settings)| settings["disableAllHooks"] == Value::Bool(true))
    {
        return Some(format!(
            "claude-code-hooks: not active: disableAllHooks is true in {}, so Claude Code runs no hook and nothing is guarded. Fix: remove disableAllHooks from that file, then restart Claude Code",
            path.display()
        ));
    }
    let settings: Vec<&Value> = parsed.iter().map(|(_, settings)| settings).collect();
    let mut missing = Vec::new();
    let mut broken = Vec::new();
    for (event, claude_event) in EVENTS {
        match event_problem(&settings, claude_event, event, var, exists) {
            None => {}
            Some(reason) if reason.is_empty() => missing.push(*claude_event),
            Some(reason) => broken.push(format!("{claude_event}: {reason}")),
        }
    }
    Some(if missing.is_empty() && broken.is_empty() {
        format!("claude-code-hooks: ok ({where_})")
    } else if broken.is_empty() {
        format!(
            "claude-code-hooks: missing: {} in {where_}. Fix: add the hooks of adapters/claude-code/settings.json, then restart Claude Code",
            missing.join(", ")
        )
    } else {
        broken.extend(
            missing
                .iter()
                .map(|claude_event| format!("{claude_event}: no hook runs adlc-next")),
        );
        format!(
            "claude-code-hooks: not active: {} in {where_}. Fix: install hook.mjs and the hooks of adapters/claude-code/settings.json as adapters/claude-code/README.md says, then restart Claude Code",
            broken.join("; ")
        )
    })
}
