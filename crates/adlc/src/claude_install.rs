//! Installs and removes the Claude Code adapter for `setup`, `disable` and `uninstall`.
//!
//! The adapter is `hook.mjs`, the `/adlc-next-update` command, the `adlc-next`,
//! `adlc-next-report-issue` and `adlc-pr-artifact` skills, the hooks of
//! the adapter's `settings.json` and the MCP server of its `mcp.json`. A Claude Code settings
//! file belongs to the user. So only the adapter's exact hook entries and server entry are
//! added or removed. Every other key and entry stays.

use serde_json::{Map, Value};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const ADAPTER_SETTINGS: &str = include_str!("../../../adapters/claude-code/settings.json");
const HOOK_FILE: &str = include_str!("../../../adapters/claude-code/hook.mjs");
const UPDATE_COMMAND_FILE: &str =
    include_str!("../../../adapters/claude-code/commands/adlc-next-update.md");
const ADAPTER_MCP: &str = include_str!("../../../adapters/claude-code/mcp.json");
/// The Claude Code folder as the adapter's hook commands write it.
const ADAPTER_DIR: &str = "$HOME/.claude";
/// The files that the adapter owns, relative to the Claude Code folder.
const OWNED_FILES: [(&str, &str); 2] = [
    ("adlc-next/hook.mjs", HOOK_FILE),
    ("commands/adlc-next-update.md", UPDATE_COMMAND_FILE),
];
/// Claude Code used to get the `/adlc-next` rules as a command at this path. Setup and doctor
/// now install the `adlc-next` skill instead. Keep removing the old file until at least
/// 2027-06-30, then remove this migration.
const LEGACY_COMMAND_FILE: &str = "commands/adlc-next.md";
/// The skills that the adapter owns, relative to the Claude Code folder. Their text depends
/// on the running core, so `setup` builds it.
const REPORT_SKILL_FILE: &str = "skills/adlc-next-report-issue/SKILL.md";
/// Claude Code used to get a settings skill at this path. Setup and doctor now remove it.
/// Keep removing the old file and its empty folder until at least 2027-06-30, then remove
/// this migration.
const LEGACY_SETTINGS_SKILL_FILE: &str = "skills/adlc-next-user-config/SKILL.md";
const NEXT_SKILL_FILE: &str = crate::doctor::NEXT_SKILL_FILE;
const SKILL_FILES: [&str; 4] = [
    NEXT_SKILL_FILE,
    REPORT_SKILL_FILE,
    crate::doctor::PR_ARTIFACT_SKILL[0].0,
    crate::doctor::PR_ARTIFACT_SKILL[1].0,
];
/// `skills` itself is not checked: a user can keep it as a link to their own folder. Each parent
/// comes before its children, so a link removal never checks a path below the link target.
const OWNED_DIRS: [&str; 7] = [
    "adlc-next",
    "commands",
    "skills/adlc-next",
    "skills/adlc-next-report-issue",
    "skills/adlc-next-user-config",
    "skills/adlc-pr-artifact",
    "skills/adlc-pr-artifact/assets",
];
/// Where the report skill finds the pin, relative to its folder, under OpenCode and here.
const OPENCODE_SKILL_PIN: &str = "../../plugins/adlc-next/binary.json";
const CLAUDE_SKILL_PIN: &str = "../../adlc-next/binary.json";
/// The absolute path of the adlc-next binary that the hook script runs, relative to the Claude Code
/// folder. `setup` writes it, so the hook never runs a bare program name.
pub(crate) const PIN_FILE: &str = "adlc-next/binary.json";
/// The report skill with the pin path of the Claude Code folder.
fn report_skill() -> String {
    crate::doctor::REPORT_SKILL.replace(OPENCODE_SKILL_PIN, CLAUDE_SKILL_PIN)
}

/// The suffix of the copy of a settings file from before its last change.
pub const BACKUP_SUFFIX: &str = ".adlc-next.bak";

/// Where Claude Code keeps the user's files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The Claude Code user folder: `CLAUDE_CONFIG_DIR`, or `.claude` in the home folder.
    pub dir: PathBuf,
    /// The folder as a hook command names it.
    pub command_dir: String,
    /// The user's Claude Code config file, which lists user MCP servers: `.claude.json` in
    /// `CLAUDE_CONFIG_DIR`, or in the home folder.
    pub config_file: PathBuf,
}

/// Finds the Claude Code user folder from the environment.
pub fn target(get: impl Fn(&str) -> Option<String>) -> Result<Target, String> {
    let home = get("HOME")
        .or_else(|| get("USERPROFILE"))
        .filter(|home| !home.is_empty());
    let default = home.as_ref().map(|home| Path::new(home).join(".claude"));
    let config_dir = get("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from);
    let dir = config_dir
        .clone()
        .or_else(|| default.clone())
        .ok_or("Cannot find the Claude Code folder: set HOME or CLAUDE_CONFIG_DIR")?;
    let config_file = config_dir
        .or_else(|| home.as_ref().map(PathBuf::from))
        .ok_or("Cannot find the Claude Code config file: set HOME or CLAUDE_CONFIG_DIR")?
        .join(".claude.json");
    if !dir.is_absolute()
        || dir
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(format!(
            "The Claude Code folder {} is not an absolute path without `..` parts. Set CLAUDE_CONFIG_DIR to an absolute path without `..`",
            dir.display()
        ));
    }
    let command_dir = if get("HOME").is_some() && Some(&dir) == default.as_ref() {
        ADAPTER_DIR.to_string()
    } else {
        let text = dir.to_str().ok_or_else(|| {
            format!(
                "The Claude Code folder {} is not UTF-8. Use a UTF-8 path",
                dir.display()
            )
        })?;
        // The path goes between double quotes in a shell command.
        let unsafe_char = |c: char| {
            c.is_control() || matches!(c, '"' | '$' | '`') || (!cfg!(windows) && c == '\\')
        };
        if text.chars().any(unsafe_char) {
            return Err(format!(
                "The Claude Code folder {text} has a character that a hook command cannot quote. Use a folder without quotes, `$`, backquotes or backslashes"
            ));
        }
        text.to_string()
    };
    Ok(Target {
        dir,
        command_dir,
        config_file,
    })
}

/// The adapter's MCP server entry, and its name.
pub fn adapter_mcp_server() -> (String, Value) {
    let config: Value = serde_json::from_str(ADAPTER_MCP).expect("adapter MCP config");
    let (name, server) = config["mcpServers"]
        .as_object()
        .and_then(|servers| servers.iter().next())
        .expect("adapter MCP server");
    (name.clone(), server.clone())
}

/// Adds the adapter's MCP server when no server has its name. A server of that name that
/// differs is the user's, and stays. Returns whether `config` changed.
pub fn merge_mcp(config: &mut Value) -> Result<bool, String> {
    let (name, server) = adapter_mcp_server();
    let servers = config
        .as_object_mut()
        .ok_or("its top level is not a JSON object")?
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("its `mcpServers` is not a JSON object")?;
    if servers.contains_key(&name) {
        return Ok(false);
    }
    servers.insert(name, server);
    Ok(true)
}

/// Removes the adapter's MCP server when it is exactly the adapter's entry. An `mcpServers`
/// object that only this removal empties goes too. Returns whether `config` changed.
pub fn remove_mcp(config: &mut Value) -> bool {
    let (name, server) = adapter_mcp_server();
    let Some(object) = config.as_object_mut() else {
        return false;
    };
    let Some(servers) = object.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return false;
    };
    if servers.get(&name) != Some(&server) {
        return false;
    }
    servers.remove(&name);
    if servers.is_empty() {
        object.remove("mcpServers");
    }
    true
}

/// The adapter's hook groups for each Claude Code event, with commands that name `command_dir`.
pub fn adapter_groups(command_dir: &str) -> Vec<(String, Value)> {
    let settings: Value = serde_json::from_str(ADAPTER_SETTINGS).expect("adapter settings");
    let mut groups = Vec::new();
    for (event, list) in settings["hooks"].as_object().expect("adapter hooks") {
        for group in list.as_array().expect("adapter event") {
            let mut group = group.clone();
            for hook in group["hooks"].as_array_mut().expect("adapter group") {
                let command = hook["command"].as_str().expect("adapter command");
                hook["command"] = Value::from(command.replace(ADAPTER_DIR, command_dir));
            }
            groups.push((event.clone(), group));
        }
    }
    groups
}

/// The commands that the adapter owns: those for `command_dir`, and the adapter's own text.
pub fn adapter_commands(command_dir: &str) -> Vec<String> {
    let mut commands = Vec::new();
    for dir in [command_dir, ADAPTER_DIR] {
        for (_, group) in adapter_groups(dir) {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                if let Some(command) = hook["command"].as_str()
                    && !commands.iter().any(|c| c == command)
                {
                    commands.push(command.to_string());
                }
            }
        }
    }
    commands
}

fn hook_command(hook: &Value) -> Option<&str> {
    (hook["type"].as_str() == Some("command"))
        .then(|| hook["command"].as_str())
        .flatten()
}

fn matches_all(group: &Value) -> bool {
    match &group["matcher"] {
        Value::Null => true,
        Value::String(matcher) => matcher.is_empty() || matcher == "*",
        _ => false,
    }
}

/// Adds each adapter group whose commands are not yet in a group that matches every call.
/// Returns whether `settings` changed. Refuses a shape that it cannot merge without loss.
pub fn merge(settings: &mut Value, groups: &[(String, Value)]) -> Result<bool, String> {
    // Work on a copy, so a refusal leaves `settings` as it was.
    let mut merged = settings.clone();
    let object = merged
        .as_object_mut()
        .ok_or("its top level is not a JSON object")?;
    let hooks = object
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or("its `hooks` is not a JSON object")?;
    let mut changed = false;
    for (event, group) in groups {
        let list = hooks
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| format!("its `hooks.{event}` is not a JSON array"))?;
        let wanted: Vec<&str> = group["hooks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(hook_command)
            .collect();
        let present = |command: &str| {
            // A group with the adapter's own matcher counts too, such as the
            // `AskUserQuestion` matcher of `PostToolUse`.
            list.iter()
                .filter(|g| matches_all(g) || g["matcher"] == group["matcher"])
                .any(|g| {
                    g["hooks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|hook| hook_command(hook) == Some(command))
                })
        };
        if wanted.iter().all(|command| present(command)) {
            continue;
        }
        list.push(group.clone());
        changed = true;
    }
    *settings = merged;
    Ok(changed)
}

/// Removes every hook entry that runs one of `commands`. A group, event list or `hooks`
/// object that only this removal empties goes too. Returns whether `settings` changed.
pub fn remove(settings: &mut Value, commands: &[String]) -> bool {
    let Some(object) = settings.as_object_mut() else {
        return false;
    };
    let Some(hooks) = object.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    let mut emptied_events = Vec::new();
    for (event, list) in hooks.iter_mut() {
        let Some(list) = list.as_array_mut() else {
            continue;
        };
        let before = list.len();
        list.retain_mut(|group| {
            let Some(entries) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let count = entries.len();
            entries.retain(|hook| {
                !hook_command(hook).is_some_and(|c| commands.iter().any(|o| o == c))
            });
            if entries.len() == count {
                return true;
            }
            changed = true;
            !entries.is_empty()
        });
        if list.is_empty() && before > 0 {
            emptied_events.push(event.clone());
        }
    }
    for event in &emptied_events {
        hooks.remove(event);
    }
    if hooks.is_empty() && !emptied_events.is_empty() {
        object.remove("hooks");
    }
    changed
}

/// What happened to one settings file.
#[derive(Debug, PartialEq, Eq)]
pub enum FileChange {
    /// The file is absent, and nothing needed to change.
    Absent,
    Unchanged,
    Created,
    /// The file changed. The backup holds its text from before.
    Changed {
        backup: PathBuf,
    },
}

fn temp_path(target: &Path) -> PathBuf {
    crate::doctor::temp_name(target)
}

/// Writes `content` to `target` through a new temporary file and a rename, with `mode`.
fn write_atomic(
    target: &Path,
    content: &[u8],
    permissions: Option<std::fs::Permissions>,
) -> io::Result<()> {
    let tmp = temp_path(target);
    // Never follow or truncate a file planted at the temporary path.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let mut result = file.write_all(content);
    if let (Ok(()), Some(permissions)) = (&result, permissions) {
        result = file.set_permissions(permissions);
    }
    let result = result.and_then(|()| file.sync_all());
    drop(file); // Windows requires the handle closed before rename or cleanup.
    let result = result.and_then(|()| std::fs::rename(&tmp, target));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Reads the settings file at `path`, applies `edit`, and writes it back only when it changed.
/// With `follow_link`, a symlink is followed, so the link stays; without it, a symlink is refused. Before a change, the old text goes to a backup
/// next to the file, with the same permissions. Without `create`, an absent file stays absent.
pub fn update_file(
    path: &Path,
    create: bool,
    follow_link: bool,
    edit: impl FnOnce(&mut Value) -> Result<bool, String>,
) -> io::Result<FileChange> {
    let path = match std::fs::symlink_metadata(path) {
        // A repository's file is not the user's: a planted link must not lead outside it.
        Ok(meta) if meta.file_type().is_symlink() && !follow_link => {
            return Err(io::Error::other(format!(
                "{} is a symlink. Replace it with a regular file, then retry",
                path.display()
            )));
        }
        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(path).map_err(|e| {
            io::Error::other(format!(
                "{} is a symlink that cannot be followed: {e}. Fix or remove the link, then retry",
                path.display()
            ))
        })?,
        _ => path.to_path_buf(),
    };
    let original = match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => {
            return Err(io::Error::other(format!(
                "Cannot read {}: {e}. Check its permissions, then retry",
                path.display()
            )));
        }
    };
    if original.is_none() && !create {
        return Ok(FileChange::Absent);
    }
    let refuse = |why: String| {
        io::Error::other(format!(
            "Cannot change {}: {why}. Fix the file by hand, then retry",
            path.display()
        ))
    };
    let mut settings = match &original {
        Some(bytes) if !String::from_utf8_lossy(bytes).trim().is_empty() => {
            serde_json::from_slice::<Value>(bytes)
                .map_err(|e| refuse(format!("it is not valid JSON ({e})")))?
        }
        _ => Value::Object(Map::new()),
    };
    if !edit(&mut settings).map_err(refuse)? {
        return Ok(if original.is_some() {
            FileChange::Unchanged
        } else {
            FileChange::Absent
        });
    }
    let mut text = serde_json::to_string_pretty(&settings).map_err(|e| refuse(e.to_string()))?;
    text.push('\n');
    let Some(original) = original else {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        write_atomic(&path, text.as_bytes(), None)?;
        return Ok(FileChange::Created);
    };
    let permissions = std::fs::metadata(&path)?.permissions();
    let mut backup = path.clone().into_os_string();
    backup.push(BACKUP_SUFFIX);
    let backup = PathBuf::from(backup);
    if std::fs::symlink_metadata(&backup).is_ok_and(|meta| !meta.file_type().is_file()) {
        return Err(io::Error::other(format!(
            "The backup path {} is not a regular file. Move it, then retry",
            backup.display()
        )));
    }
    write_atomic(&backup, &original, Some(permissions.clone()))?;
    // Claude Code can write its settings at any time. Do not overwrite a newer change.
    if std::fs::read(&path).ok().as_deref() != Some(original.as_slice()) {
        return Err(io::Error::other(format!(
            "{} changed while adlc-next was updating it. Retry",
            path.display()
        )));
    }
    write_atomic(&path, text.as_bytes(), Some(permissions))?;
    Ok(FileChange::Changed { backup })
}

fn check_owned_paths(dir: &Path, links: crate::doctor::LinkAction) -> io::Result<()> {
    for name in OWNED_DIRS {
        crate::doctor::check_managed_path(&dir.join(name), crate::doctor::ManagedKind::Dir, links)?;
    }
    for name in OWNED_FILES
        .map(|(name, _)| name)
        .into_iter()
        .chain([PIN_FILE, LEGACY_COMMAND_FILE, LEGACY_SETTINGS_SKILL_FILE])
        .chain(SKILL_FILES)
    {
        crate::doctor::check_managed_path(
            &dir.join(name),
            crate::doctor::ManagedKind::File,
            links,
        )?;
    }
    Ok(())
}

fn report(out: &mut impl Write, label: &str, path: &Path, change: &FileChange) -> io::Result<()> {
    match change {
        FileChange::Absent => Ok(()),
        FileChange::Unchanged => writeln!(out, "{label}: up to date ({})", path.display()),
        FileChange::Created => writeln!(out, "{label}: created ({})", path.display()),
        FileChange::Changed { backup } => writeln!(
            out,
            "{label}: changed ({}); the old file is at {}",
            path.display(),
            backup.display()
        ),
    }
}

/// The project settings files that can hold the adapter's hooks. Refuses a symlinked
/// `.claude` folder, so that no write leaves the repository.
fn project_files(project: &Path) -> io::Result<[PathBuf; 2]> {
    let folder = project.join(".claude");
    if std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(io::Error::other(format!(
            "{} is a symlink. Replace it with a folder, then retry",
            folder.display()
        )));
    }
    Ok([
        folder.join("settings.json"),
        folder.join("settings.local.json"),
    ])
}

/// `adlc-next setup`: installs the adapter files and merges the hooks into the user's
/// settings, and into the project's `.claude/settings.json` when `project` is given. It merges
/// the MCP server into the user's config file, and into the project's `.mcp.json` when
/// `project` is given.
/// Without `project`, it skips Claude Code when the Claude Code folder does not exist.
/// Returns whether anything changed.
/// `pin` is the adlc-next binary that the hook runs.
pub fn enable(
    target: &Target,
    project: Option<&Path>,
    pin: &Path,
    out: &mut impl Write,
) -> io::Result<bool> {
    enable_with(target, project, pin, crate::doctor::LinkAction::Refuse, out)
}

/// Doctor's refresh: like `enable`, and it removes a link at a managed path before it installs.
pub(crate) fn refresh(target: &Target, pin: &Path, out: &mut impl Write) -> io::Result<bool> {
    enable_with(target, None, pin, crate::doctor::LinkAction::Remove, out)
}

fn enable_with(
    target: &Target,
    project: Option<&Path>,
    pin: &Path,
    links: crate::doctor::LinkAction,
    out: &mut impl Write,
) -> io::Result<bool> {
    if project.is_none() && !target.dir.is_dir() {
        writeln!(
            out,
            "claude-code: skipped: {} does not exist. Install Claude Code, then run adlc-next setup claude-code",
            target.dir.display()
        )?;
        return Ok(false);
    }
    check_owned_paths(&target.dir, links)?;
    let mut skills = vec![
        (NEXT_SKILL_FILE, crate::doctor::NEXT_SKILL.to_string()),
        (REPORT_SKILL_FILE, report_skill()),
    ];
    skills.extend(
        crate::doctor::PR_ARTIFACT_SKILL.map(|(name, content)| (name, content.to_string())),
    );
    let pin = crate::doctor::encode_pin(pin)?;
    let mut changed = false;
    // The hook file must exist before a hook names it.
    let files = OWNED_FILES
        .iter()
        .map(|(name, content)| (*name, *content))
        .chain(
            skills
                .iter()
                .map(|(name, content)| (*name, content.as_str())),
        );
    for (name, content) in files {
        changed |= write_owned(&target.dir.join(name), content)?;
    }
    changed |= remove_legacy_command(&target.dir.join(LEGACY_COMMAND_FILE))?;
    changed |= crate::doctor::remove_legacy_skill(&target.dir.join(LEGACY_SETTINGS_SKILL_FILE))?;
    changed |= write_pin(&target.dir.join(PIN_FILE), &pin)?;
    writeln!(
        out,
        "claude-code-adapter: {} ({})",
        if changed { "installed" } else { "up to date" },
        target.dir.join("adlc-next").display()
    )?;
    let groups = adapter_groups(&target.command_dir);
    let mut files = vec![target.dir.join("settings.json")];
    if let Some(project) = project {
        let path = project_files(project)?[0].clone();
        if !files.contains(&path) {
            files.push(path);
        }
    }
    for (index, path) in files.iter().enumerate() {
        let change = update_file(path, true, index == 0, |settings| merge(settings, &groups))?;
        changed |= change != FileChange::Unchanged;
        report(out, "claude-code-hooks", path, &change)?;
    }
    let change = update_file(&target.config_file, true, true, merge_mcp)?;
    changed |= change != FileChange::Unchanged;
    report(out, "claude-code-mcp", &target.config_file, &change)?;
    // A cloud session loads MCP servers only from the repository's `.mcp.json`.
    if let Some(project) = project {
        let path = project_mcp_file(project);
        let change = update_file(&path, true, false, merge_mcp)?;
        changed |= change != FileChange::Unchanged;
        report(out, "claude-code-mcp", &path, &change)?;
    }
    Ok(changed)
}

/// Removes the old `/adlc-next` command file when an earlier version left it. Returns whether
/// it removed one.
fn remove_legacy_command(path: &Path) -> io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io::Error::other(format!(
            "Cannot remove {}: {e}. Check its permissions, then retry",
            path.display()
        ))),
    }
}

/// Writes `content` to the adapter file at `path` unless it already holds it. Returns whether
/// it changed.
fn write_owned(path: &Path, content: &str) -> io::Result<bool> {
    // The adapter files have fixed names in the config folder. A `..` part is never one of them.
    if path
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "Cannot write {}: the path has a `..` part. Set CLAUDE_CONFIG_DIR to an absolute path without `..`",
                path.display()
            ),
        ));
    }
    if std::fs::read(path).is_ok_and(|bytes| bytes == content.as_bytes()) {
        return Ok(false);
    }
    std::fs::create_dir_all(path.parent().expect("adapter folder"))?;
    crate::doctor::write_plugin_file(path, content, &temp_path(path)).map_err(|e| {
        io::Error::other(format!(
            "Cannot write {}: {e}. Check that its folder is writable",
            path.display()
        ))
    })?;
    Ok(true)
}

/// Writes ADLC's pin `pin` to `path` unless it already holds it. Returns whether it changed.
fn write_pin(path: &Path, pin: &str) -> io::Result<bool> {
    if std::fs::read(path).is_ok_and(|bytes| bytes == pin.as_bytes()) {
        return Ok(false);
    }
    crate::doctor::write_plugin_file(path, pin, &temp_path(path)).map_err(|e| {
        io::Error::other(format!(
            "Cannot write {}: {e}. Check that its folder is writable",
            path.display()
        ))
    })?;
    Ok(true)
}

/// The repository's MCP server file, which Claude Code loads in every session of the
/// repository, cloud sessions included.
pub fn project_mcp_file(project: &Path) -> PathBuf {
    project.join(".mcp.json")
}

/// `adlc-next disable` and `uninstall`: removes the adapter's hook entries from the user's
/// settings and from the project's settings files, then the adapter files. Returns whether
/// anything changed.
pub fn remove_all(
    target: &Target,
    project: Option<&Path>,
    out: &mut impl Write,
) -> io::Result<bool> {
    check_owned_paths(&target.dir, crate::doctor::LinkAction::Refuse)?;
    let commands = adapter_commands(&target.command_dir);
    let mut files = vec![target.dir.join("settings.json")];
    if let Some(project) = project {
        for path in project_files(project)? {
            if !files.contains(&path) {
                files.push(path);
            }
        }
    }
    let mut changed = false;
    for (index, path) in files.iter().enumerate() {
        let change = update_file(path, false, index == 0, |settings| {
            Ok(remove(settings, &commands))
        })?;
        if let FileChange::Changed { backup } = change {
            changed = true;
            writeln!(
                out,
                "claude-code-hooks: removed ({}); the old file is at {}",
                path.display(),
                backup.display()
            )?;
        }
    }
    let mut mcp_files = vec![(target.config_file.clone(), true)];
    if let Some(project) = project {
        mcp_files.push((project_mcp_file(project), false));
    }
    for (path, follow_link) in mcp_files {
        if let FileChange::Changed { backup } =
            update_file(&path, false, follow_link, |config| Ok(remove_mcp(config)))?
        {
            changed = true;
            writeln!(
                out,
                "claude-code-mcp: removed ({}); the old file is at {}",
                path.display(),
                backup.display()
            )?;
        }
    }
    for name in OWNED_FILES
        .map(|(name, _)| name)
        .into_iter()
        .chain([PIN_FILE, LEGACY_COMMAND_FILE, LEGACY_SETTINGS_SKILL_FILE])
        .chain(SKILL_FILES)
    {
        let path = target.dir.join(name);
        match std::fs::remove_file(&path) {
            Ok(()) => changed = true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(io::Error::other(format!(
                    "Cannot remove {}: {e}. Check its permissions, then retry",
                    path.display()
                )));
            }
        }
    }
    // Only the adapter's own folders go. Claude Code keeps other commands in `commands`, and
    // other skills in `skills`. A skill folder that holds other files stays.
    for name in [
        "adlc-next",
        "skills/adlc-next",
        "skills/adlc-next-report-issue",
        "skills/adlc-next-user-config",
        "skills/adlc-pr-artifact/assets",
        "skills/adlc-pr-artifact",
    ] {
        let _ = std::fs::remove_dir(target.dir.join(name));
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_conformance::test_paths::fixture_path;
    use serde_json::json;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.to_string())
        }
    }

    #[test]
    fn the_default_folder_keeps_the_adapter_command_text() {
        let home = fixture_path("/home/a");
        let found = target(env(&[("HOME", home.as_str())])).unwrap();
        assert_eq!(found.dir, Path::new(&fixture_path("/home/a/.claude")));
        assert_eq!(found.command_dir, "$HOME/.claude");
        let adapter: Value = serde_json::from_str(ADAPTER_SETTINGS).unwrap();
        let mut settings = json!({});
        merge(&mut settings, &adapter_groups(&found.command_dir)).unwrap();
        assert_eq!(settings, adapter);
    }

    #[test]
    fn a_config_dir_is_written_into_the_commands() {
        let (home, config) = (fixture_path("/home/a"), fixture_path("/cfg/claude"));
        let found = target(env(&[
            ("HOME", home.as_str()),
            ("CLAUDE_CONFIG_DIR", config.as_str()),
        ]))
        .unwrap();
        assert_eq!(found.command_dir, config);
        let commands = adapter_commands(&found.command_dir);
        assert!(commands.contains(&format!(
            "node \"{config}/adlc-next/hook.mjs\" pre-tool-use"
        )));
        // The adapter's own text is also the adapter's, so removal finds a manual install.
        assert!(commands.contains(&"node \"$HOME/.claude/adlc-next/hook.mjs\" stop".to_string()));
        for refused in ["rel", "/home/u/../other/.claude"] {
            assert!(
                target(env(&[("CLAUDE_CONFIG_DIR", refused)])).is_err(),
                "{refused}"
            );
        }
        // A file write outside the target's fixed names refuses a `..` part too.
        let error = write_owned(Path::new("/home/u/.claude/../x"), "text").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(
            target(env(&[(
                "CLAUDE_CONFIG_DIR",
                fixture_path("/a\"b").as_str()
            )]))
            .is_err()
        );
        assert!(target(env(&[])).is_err());
    }

    #[test]
    fn removal_keeps_foreign_hooks_in_a_shared_group() {
        let command = "node \"$HOME/.claude/adlc-next/hook.mjs\" stop";
        let mut settings = json!({"hooks": {"Stop": [{"hooks": [
            {"type": "command", "command": "mine"},
            {"type": "command", "command": command},
        ]}], "SessionStart": []}});
        assert!(remove(&mut settings, &adapter_commands(ADAPTER_DIR)));
        assert_eq!(
            settings,
            json!({"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "mine"}]}], "SessionStart": []}})
        );
    }

    #[test]
    fn merge_refuses_shapes_it_cannot_keep() {
        let groups = adapter_groups(ADAPTER_DIR);
        for bad in [
            json!([]),
            json!({"hooks": []}),
            json!({"hooks": {"Stop": {}}}),
        ] {
            let mut settings = bad.clone();
            assert!(merge(&mut settings, &groups).is_err(), "{bad}");
            assert_eq!(settings, bad);
        }
    }

    #[test]
    fn the_config_file_follows_the_claude_code_folder() {
        let (home, config) = (fixture_path("/home/a"), fixture_path("/cfg/claude"));
        let found = target(env(&[("HOME", home.as_str())])).unwrap();
        assert_eq!(
            found.config_file,
            Path::new(&fixture_path("/home/a/.claude.json"))
        );
        let found = target(env(&[
            ("HOME", home.as_str()),
            ("CLAUDE_CONFIG_DIR", config.as_str()),
        ]))
        .unwrap();
        assert_eq!(
            found.config_file,
            Path::new(&fixture_path("/cfg/claude/.claude.json"))
        );
    }

    #[test]
    fn a_narrow_matcher_does_not_count_as_installed() {
        let groups = adapter_groups(ADAPTER_DIR);
        let command = "node \"$HOME/.claude/adlc-next/hook.mjs\" pre-tool-use";
        let mut settings = json!({"hooks": {"PreToolUse": [
            {"matcher": "Bash", "hooks": [{"type": "command", "command": command}]}
        ]}});
        merge(&mut settings, &groups).unwrap();
        assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
    }
}
