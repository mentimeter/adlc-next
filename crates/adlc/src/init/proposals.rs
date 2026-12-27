//! Detect setup proposals and apply them only after the owner's approval.
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

const MARKER: &str = "<!-- adlc-or-bypass:routes -->";

#[derive(Deserialize)]
struct Routes {
    version: u64,
    critical: Vec<Route>,
}

#[derive(Deserialize)]
struct Route {
    #[serde(rename = "id")]
    _id: String,
    level: Level,
    globs: Vec<String>,
    tokens: Vec<String>,
    #[serde(rename = "why")]
    _why: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Level {
    Always,
    Content,
}

fn markdown_json(text: &str) -> Result<String, &'static str> {
    let mut markers = text.match_indices(MARKER);
    let Some((at, _)) = markers.next() else {
        return Err("missing routes marker");
    };
    if markers.next().is_some() {
        return Err("multiple routes markers");
    }
    let mut fence = 0;
    let mut is_json = false;
    let mut blocks = Vec::new();
    let mut block = String::new();
    for line in text[at + MARKER.len()..].lines() {
        let trimmed = line.trim();
        let ticks = trimmed.bytes().take_while(|byte| *byte == b'`').count();
        if fence == 0 && ticks >= 3 {
            fence = ticks;
            is_json = trimmed[ticks..].trim() == "json";
            block.clear();
        } else if fence > 0 && ticks >= fence && trimmed[ticks..].trim().is_empty() {
            if is_json {
                blocks.push(std::mem::take(&mut block));
            }
            fence = 0;
        } else if fence > 0 && is_json {
            block.push_str(line);
            block.push('\n');
        }
    }
    if fence > 0 || blocks.len() != 1 {
        return Err("expected one closed json fence after the routes marker");
    }
    Ok(blocks.pop().expect("one block"))
}

fn read_routes(top: &Path) -> Result<Option<(Routes, &'static str)>, String> {
    for (name, markdown) in [
        (".adlc/critical-routes.json", false),
        (".adlc/critical-routes.md", true),
    ] {
        let path = top.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("Cannot inspect {name}: {e}")),
            Ok(meta) if !meta.file_type().is_file() => {
                return Err(format!("{name} is not a regular file"));
            }
            Ok(_) => {}
        }
        let text = adlc_paths::config::read_regular_to_string(&path)
            .map_err(|e| format!("Cannot read {name}: {e}"))?;
        let text = if markdown {
            markdown_json(&text).map_err(|e| format!("{name}: {e}"))?
        } else {
            text
        };
        let routes: Routes =
            serde_json::from_str(&text).map_err(|e| format!("{name}: invalid routes JSON: {e}"))?;
        if routes.version != 1 {
            return Err(format!("{name}: expected version 1"));
        }
        return Ok(Some((routes, name)));
    }
    Ok(None)
}

fn add_unique(items: &mut Vec<String>, item: String) {
    if !items.contains(&item) {
        items.push(item);
    }
}

fn safe_pattern(path: &str) -> bool {
    adlc_paths::config::relative_pattern(path).is_ok() && !path.chars().any(char::is_control)
}

fn candidate(path: &str) -> bool {
    if !safe_pattern(path) || path.contains(['*', '\u{fffd}']) {
        return false;
    }
    let parts: Vec<_> = path.split('/').collect();
    if parts
        .iter()
        .any(|part| matches!(*part, "test" | "tests" | "fixture" | "fixtures"))
    {
        return false;
    }
    // The packs name their own test files, test support files and dependency folders.
    if adlc_signals::test_support(path) {
        return false;
    }
    if let Ok(packs) = adlc_packs::manifest::builtin()
        && packs.iter().any(|pack| {
            pack.is_test(path)
                || pack
                    .setup
                    .as_ref()
                    .and_then(|setup| setup.dependencies.as_deref())
                    .is_some_and(|folder| parts.contains(&folder))
        })
    {
        return false;
    }
    let Some((stem, extension)) = parts.last().unwrap_or(&path).rsplit_once('.') else {
        return false;
    };
    if stem.ends_with(".test") || stem.ends_with(".spec") {
        return false;
    }
    if !matches!(
        extension,
        "ts" | "tsx" | "js" | "jsx" | "json" | "rb" | "rs" | "py"
    ) {
        return false;
    }
    let flags = stem.to_ascii_lowercase().contains("flags")
        || (parts.contains(&"feature-flags")
            && matches!(stem, "index" | "registry" | "definitions" | "config"));
    flags
        || matches!(
            stem,
            "flag-registry"
                | "flagRegistry"
                | "flag_registry"
                | "analytics"
                | "analytics-helper"
                | "analyticsHelper"
                | "analytics_helper"
        )
}

/// The folder of the reference `storybook` practice, from the repository root.
pub(super) const STORY_PACK_DIR: &str = ".adlc-packs/storybook";
/// The files of the reference practice, as the binary ships them (`packs/practices/storybook/`).
const STORY_PACK: [(&str, &str); 4] = [
    (
        "pack.json",
        include_str!("../../../../packs/practices/storybook/pack.json"),
    ),
    (
        "settings.json",
        include_str!("../../../../packs/practices/storybook/settings.json"),
    ),
    (
        "stories.mjs",
        include_str!("../../../../packs/practices/storybook/stories.mjs"),
    ),
    (
        "builder.md",
        include_str!("../../../../packs/practices/storybook/builder.md"),
    ),
];
/// What the old built-in `storybook` pack held, and the practice keeps: the commands and the
/// globs of `packs.storybook`.
/// The trust root that protects the files of the pack folder.
const TRUST_ROOT: &str = ".adlc-packs/**";
const OLD_KEYS: [&str; 5] = ["build", "test", "components", "exclude", "stories"];

/// The move to the `storybook` practice (contract §11.2, "The storybook practice").
#[derive(Debug, Default)]
struct StoryMove {
    /// The old `packs.storybook` settings, as the config has them. Empty for a repository that
    /// never had the built-in pack.
    old: serde_json::Map<String, Value>,
    /// The build command that `package.json` suggests, when the config sets none, as a command
    /// object.
    build: Option<Value>,
    /// The old `build` and `test` commands as command objects (`argv` and `env`), by key.
    commands: serde_json::Map<String, Value>,
    /// Why an old command cannot move. The move is not applied until the owner rewrites it.
    refusal: Option<String>,
    /// The pack folder is written. False when the repository lists a `storybook` external pack.
    write_pack: bool,
    /// The config names the removed built-in pack in `packs.use` or sets `packs.storybook`.
    from_builtin: bool,
}

#[derive(Default)]
pub(super) struct Proposals {
    pub lines: Vec<String>,
    sensitive: Option<Vec<String>>,
    judge_paths: Option<Vec<String>>,
    story: Option<StoryMove>,
    /// The `repositoryChecks` entries to add.
    repository_checks: Vec<Value>,
    /// The `models.families` list to write.
    model_families: Option<Vec<String>>,
}

pub(super) fn detect(top: &Path, config: &Value, rules: &adlc_signals::RepoRules) -> Proposals {
    let mut found = Proposals::default();
    let lines = &mut found.lines;
    match read_routes(top) {
        Ok(Some((routes, name))) => {
            let mut paths = Vec::new();
            for path in &rules.sensitive {
                add_unique(&mut paths, path.clone());
            }
            let mut proposed = false;
            let mut tokens = 0;
            let mut content = 0;
            let mut invalid = 0;
            for route in routes.critical {
                tokens += route.tokens.len();
                if matches!(route.level, Level::Content) {
                    content += 1;
                    continue;
                }
                for glob in route.globs {
                    if !safe_pattern(&glob) {
                        invalid += 1;
                    } else if !paths.contains(&glob) {
                        paths.push(glob);
                        proposed = true;
                    }
                }
            }
            lines.push(format!("critical routes: {name}; skipped {content} content routes, {tokens} tokens and {invalid} invalid globs"));
            if proposed {
                lines.push(format!(
                    "proposal: signals.sensitive-code.paths = {} (review and apply; not written)",
                    json!(paths)
                ));
                found.sensitive = Some(paths);
            }
        }
        Ok(None) => {}
        Err(error) => lines.push(format!(
            "critical routes: warning: {error}. Fix the file to get a proposal."
        )),
    }

    match crate::git::git(top, &["ls-files", "-z"]) {
        Ok(tracked) => {
            let mut paths = Vec::new();
            for path in rules.judge_paths.first().into_iter().flatten() {
                add_unique(&mut paths, path.clone());
            }
            let mut added = 0;
            let mut omitted = 0;
            for path in tracked.split('\0').filter(|path| candidate(path)) {
                if paths.iter().any(|existing| existing == path) {
                    continue;
                }
                if added == 20 {
                    omitted += 1;
                    continue;
                }
                paths.push(path.to_owned());
                added += 1;
            }
            if added > 0 {
                lines.push(format!("proposal: signals.behavior-change.judgePaths = {} (review and apply; not written; {omitted} more candidates omitted)", json!(paths)));
                found.judge_paths = Some(paths);
            }
        }
        Err(error) => lines.push(format!(
            "judge paths: warning: cannot list tracked files: {}",
            error.message
        )),
    }

    story_proposal(top, config, &mut found);
    found
}

impl StoryMove {
    /// Put the old component, exclude and story globs into the places of `pack.json` that hold
    /// the shipped defaults, so that the places agree.
    fn rewrite_globs(&self, pack: &mut Value) {
        let default: Value = serde_json::from_str(STORY_PACK[1].1).unwrap_or(Value::Null);
        let shipped: Value = serde_json::from_str(STORY_PACK[0].1).unwrap_or(Value::Null);
        let strings = |value: &Value| value.as_array().cloned().unwrap_or_default();
        let components = strings(&shipped["practices"][0]["measure"]["targets"][0]["paths"]);
        let stories = strings(&default["stories"]);
        let practice = &mut pack["practices"][0];
        if let Some(new) = self.old.get("components").and_then(Value::as_array) {
            swap(&mut practice["when"]["paths"], &components, new);
            swap(
                &mut practice["measure"]["targets"][0]["paths"],
                &components,
                new,
            );
            swap(
                &mut practice["measure"]["targets"][1]["paths"],
                &components,
                new,
            );
        }
        if let Some(new) = self.old.get("stories").and_then(Value::as_array) {
            swap(&mut practice["when"]["paths"], &stories, new);
            swap(&mut practice["files"]["paths"], &stories, new);
            swap(
                &mut practice["measure"]["targets"][1]["paths"],
                &stories,
                new,
            );
        }
        // `exclude` and the test globs act on the missing-story check only, and they are in
        // `settings.json`. A change to an excluded component still runs the story build.
    }
}

fn story_proposal(top: &Path, config: &Value, found: &mut Proposals) {
    let packs = &config["packs"];
    let from_builtin = packs.get("storybook").is_some()
        || packs["use"]
            .as_array()
            .is_some_and(|packs| packs.iter().any(|pack| pack == "storybook"));
    let external = packs["external"]
        .as_array()
        .is_some_and(|list| list.iter().any(|entry| entry["id"] == "storybook"));
    let detected =
        fs::symlink_metadata(top.join(".storybook")).is_ok_and(|meta| meta.file_type().is_dir());
    if external || !(from_builtin || detected) {
        // A repository that lists a `storybook` pack keeps it. Only the old names move.
        if external && from_builtin {
            found.story = Some(StoryMove {
                old: old_settings(packs),
                from_builtin: true,
                ..StoryMove::default()
            });
            found.lines.push(format!(
                "proposal: Storybook move; remove `storybook` from packs.use and packs.storybook, because the `storybook` practice of {STORY_PACK_DIR} replaces the built-in pack (review and apply; not written)"
            ));
        }
        return;
    }
    let mut story = StoryMove {
        old: old_settings(packs),
        write_pack: true,
        from_builtin,
        ..StoryMove::default()
    };
    for key in ["build", "test"] {
        match story.old.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(line)) => match command_object(line) {
                Ok(command) => {
                    story.commands.insert(key.to_owned(), command);
                }
                Err(why) => {
                    story.refusal = Some(format!("`packs.storybook.{key}` {} {why}", json!(line)));
                    break;
                }
            },
            Some(_) => {
                story.refusal = Some(format!(
                    "`packs.storybook.{key}` is not a command line string."
                ));
                break;
            }
        }
    }
    let build = (!story.old.contains_key("build"))
        .then(|| {
            super::read_package(top).and_then(|package| {
                package["scripts"]["build-storybook"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(|_| {
                        json!({"argv": [
                            adlc_packs::static_commands::package_manager(top),
                            "run",
                            "build-storybook"
                        ]})
                    })
            })
        })
        .flatten();
    if let Some(why) = &story.refusal {
        found.lines.push(format!(
            "refused: Storybook move; {why} Write the command as one program and its arguments, with no shell syntax, then run init again. The move to the `storybook` practice was not offered."
        ));
        found.story = Some(story);
        return;
    }
    let instruction = match (story.old.get("build"), &build) {
        (Some(old), _) => {
            let new = story
                .commands
                .get("build")
                .map_or(json!(null), Value::clone);
            format!(
                "move packs.storybook.build {old} to build in {STORY_PACK_DIR}/settings.json as {new}"
            )
        }
        (None, Some(command)) => {
            format!("set build in {STORY_PACK_DIR}/settings.json to {command}")
        }
        (None, None) => {
            format!("set build in {STORY_PACK_DIR}/settings.json to your story build command")
        }
    };
    story.build = build;
    let what = if from_builtin {
        "Storybook move; the built-in `storybook` pack is gone, so write the `storybook` practice to the pack folder, list it in packs.external, remove `storybook` from packs.use and packs.storybook, copy the old globs to packs.visual-check, add .adlc-packs/** to signals.trust-root-change.paths and"
    } else {
        "Storybook found (.storybook/); write the `storybook` practice to the pack folder, list it in packs.external, add .adlc-packs/** to signals.trust-root-change.paths and"
    };
    found.lines.push(format!(
        "proposal: {what} {instruction} (review and apply; not written)"
    ));
    found.story = Some(story);
}

fn old_settings(packs: &Value) -> serde_json::Map<String, Value> {
    packs["storybook"]
        .as_object()
        .map(|fields| {
            fields
                .iter()
                .filter(|(key, _)| OLD_KEYS.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// A word `NAME=value`, split.
fn env_word(word: &str) -> Option<(&str, &str)> {
    word.split_once('=').filter(|(key, _)| {
        key.chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
            && key.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
    })
}

/// A command line of the old built-in pack as a command object: `{"argv": [...], "env": {...}}`
/// (contract §11.2, "The storybook practice"). The old pack split a line into words with quotes
/// and ran no shell, so only a line that a shell would read the same way converts: leading
/// `NAME=value` words go to `env`, the rest to `argv`. The error says what the owner must change.
fn command_object(line: &str) -> Result<Value, String> {
    let mut words: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in line.chars() {
        if let Some(open) = quote {
            if c == open {
                quote = None;
            } else if c == '\n' || (open == '"' && matches!(c, '$' | '`' | '\\')) {
                return Err(format!(
                    "holds `{c}` inside quotes, which a shell reads differently."
                ));
            } else {
                current.get_or_insert_with(String::new).push(c);
            }
        } else if c == '\'' || c == '"' {
            quote = Some(c);
            current.get_or_insert_with(String::new);
        } else if c.is_whitespace() {
            words.extend(current.take());
        } else if "&|;<>()$`\\*?[]{}~#!\n".contains(c) {
            return Err(format!("uses the shell character `{c}`."));
        } else {
            current.get_or_insert_with(String::new).push(c);
        }
    }
    if quote.is_some() {
        return Err("has a quote that never closes.".into());
    }
    words.extend(current);
    let mut env = serde_json::Map::new();
    let mut rest = words.as_slice();
    while let Some((word, tail)) = rest.split_first() {
        let Some((key, value)) = env_word(word) else {
            break;
        };
        env.insert(key.to_owned(), json!(value));
        rest = tail;
    }
    let Some(program) = rest.first() else {
        return Err("names no program.".into());
    };
    let program_path = std::path::Path::new(program);
    let outside = program_path.has_root()
        || matches!(
            program_path.components().next(),
            Some(std::path::Component::Prefix(_))
        )
        || program.split(['/', '\\']).any(|part| part == "..");
    if outside {
        return Err(format!(
            "starts with `{program}`, which is not a plain program name or a path inside the repository."
        ));
    }
    let mut command = json!({"argv": rest});
    if !env.is_empty() {
        command["env"] = Value::Object(env);
    }
    Ok(command)
}

/// `value` with every item of `from` that is a string in `old` replaced by `new`, in place.
fn swap(value: &mut Value, old: &[Value], new: &[Value]) {
    if let Some(list) = value.as_array_mut()
        && list.iter().all(Value::is_string)
        && list.iter().any(|item| old.contains(item))
    {
        let mut out: Vec<Value> = Vec::new();
        for item in list.drain(..) {
            if old.contains(&item) {
                for add in new {
                    if !out.contains(add) {
                        out.push(add.clone());
                    }
                }
            } else if !out.contains(&item) {
                out.push(item);
            }
        }
        *list = out;
    }
}

/// Add a value at an object path without rewriting unrelated JSON members.
fn set_path(text: &mut String, keys: &[&str], value: Value) -> bool {
    use serde_json::value::RawValue;
    use std::collections::BTreeMap;

    let edit = {
        let root: &RawValue = serde_json::from_str(text).expect("validated JSON");
        let mut current = root;
        let mut edit = None;
        for (index, key) in keys.iter().enumerate() {
            let fields: BTreeMap<String, &RawValue> =
                serde_json::from_str(current.get()).expect("validated object");
            if let Some(child) = fields.get(*key) {
                if index + 1 == keys.len() {
                    let old: Value = serde_json::from_str(child.get()).expect("validated value");
                    if old != value {
                        let start = child.get().as_ptr() as usize - text.as_ptr() as usize;
                        let end = start + child.get().len();
                        // Append new array items while retaining the bytes of existing items.
                        let replacement =
                            if let (Some(old), Some(new)) = (old.as_array(), value.as_array()) {
                                let distinct = old
                                    .iter()
                                    .enumerate()
                                    .all(|(i, item)| !old[..i].contains(item));
                                if distinct && new.starts_with(old) {
                                    let raw = child.get();
                                    let before_close = &raw[1..raw.len() - 1];
                                    let at = 1 + before_close.trim_end().len();
                                    let added = new[old.len()..]
                                        .iter()
                                        .map(Value::to_string)
                                        .collect::<Vec<_>>()
                                        .join(",");
                                    format!(
                                        "{}{}{}{}",
                                        &raw[..at],
                                        if old.is_empty() { "" } else { "," },
                                        added,
                                        &raw[at..]
                                    )
                                } else {
                                    value.to_string()
                                }
                            } else {
                                value.to_string()
                            };
                        edit = Some((start, end, replacement));
                    }
                    break;
                }
                current = child;
                continue;
            }
            let mut nested = value.clone();
            for &remaining in keys[index + 1..].iter().rev() {
                nested = json!({(remaining): nested});
            }
            let raw = current.get();
            let before_close = &raw[1..raw.len() - 1];
            let at = 1 + before_close.trim_end().len();
            let offset = raw.as_ptr() as usize - text.as_ptr() as usize + at;
            let insertion = format!(
                "{}{}:{}",
                if fields.is_empty() { "" } else { "," },
                json!(key),
                nested
            );
            edit = Some((offset, offset, insertion));
            break;
        }
        edit
    };
    if let Some((start, end, replacement)) = edit {
        text.replace_range(start..end, &replacement);
        true
    } else {
        false
    }
}

impl Proposals {
    /// Adds the repository check proposals and their lines.
    pub fn add_repository_checks(&mut self, found: crate::repository_check_proposals::Proposals) {
        for proposal in found.entries {
            self.lines.push(proposal.line);
            self.repository_checks.push(proposal.entry);
        }
        self.lines.extend(found.lines);
    }

    /// Adds the model families proposal or its refusals.
    pub fn add_model_families(&mut self, found: crate::model_proposals::Proposals) {
        self.lines.extend(found.lines);
        self.model_families = found.families;
    }

    /// Whether the config names the removed built-in `storybook` pack, so that applying moves it.
    pub fn moves_builtin_storybook(&self) -> bool {
        self.story.as_ref().is_some_and(|story| story.from_builtin)
    }

    /// The files of the `storybook` practice that applying writes: path from the repository root
    /// and text. None when no pack folder is written. The commands and globs of the old
    /// built-in pack go into `settings.json` and `pack.json`.
    pub fn pack_files(&self) -> Option<Vec<(String, String)>> {
        let story = self
            .story
            .as_ref()
            .filter(|story| story.write_pack && story.refusal.is_none())?;
        let mut files = Vec::new();
        for (name, text) in STORY_PACK {
            let mut value: Value = serde_json::from_str(text).unwrap_or(Value::Null);
            let text = match name {
                "settings.json" => {
                    for key in ["exclude", "stories"] {
                        if let Some(old) = story.old.get(key) {
                            value[key] = old.clone();
                        }
                    }
                    for key in ["build", "test"] {
                        match story.old.get(key) {
                            Some(Value::Null) => value[key] = Value::Null,
                            Some(_) => value[key] = story.commands[key].clone(),
                            None => {}
                        }
                    }
                    if !story.old.contains_key("build")
                        && let Some(build) = &story.build
                    {
                        value["build"] = build.clone();
                    }
                    format!("{}\n", serde_json::to_string_pretty(&value).expect("JSON"))
                }
                "pack.json" => {
                    story.rewrite_globs(&mut value);
                    format!("{}\n", serde_json::to_string_pretty(&value).expect("JSON"))
                }
                _ => text.to_owned(),
            };
            files.push((format!("{STORY_PACK_DIR}/{name}"), text));
        }
        Some(files)
    }

    /// Apply only the proposals shown to the owner, to the config text built by init.
    pub fn apply(&self, text: &mut String) -> Vec<&'static str> {
        let mut changed = Vec::new();
        if !self.repository_checks.is_empty() {
            let config: Value = serde_json::from_str(text).expect("validated JSON");
            let mut checks = config["repositoryChecks"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            checks.extend(self.repository_checks.iter().cloned());
            if set_path(text, &["repositoryChecks"], json!(checks)) {
                changed.push("repositoryChecks");
            }
        }
        if let Some(families) = &self.model_families
            && set_path(text, &["models", "families"], json!(families))
        {
            changed.push("models.families");
        }
        if let Some(paths) = &self.sensitive
            && set_path(text, &["signals", "sensitive-code", "paths"], json!(paths))
        {
            changed.push("signals.sensitive-code.paths");
        }
        if let Some(paths) = &self.judge_paths
            && set_path(
                text,
                &["signals", "behavior-change", "judgePaths"],
                json!(paths),
            )
        {
            changed.push("signals.behavior-change.judgePaths");
        }
        if let Some(story) = self.story.as_ref().filter(|story| story.refusal.is_none()) {
            let mut config: Value = serde_json::from_str(text).expect("validated JSON");
            let packs = config["packs"].as_object_mut().expect("init adds packs");
            packs.remove("storybook");
            if let Some(list) = packs.get_mut("use").and_then(Value::as_array_mut) {
                list.retain(|pack| pack != "storybook");
            }
            if story.write_pack {
                let external = packs.entry("external").or_insert_with(|| json!([]));
                if let Some(list) = external.as_array_mut() {
                    list.push(json!({"id": "storybook", "path": STORY_PACK_DIR}));
                }
            }
            // The practice needs no other pack, and `visual-check` has its own story globs.
            if let Some(visual) = packs.get_mut("visual-check").and_then(Value::as_object_mut) {
                for (old, new) in [
                    ("stories", "storyGlobs"),
                    ("components", "componentGlobs"),
                    ("exclude", "componentExclude"),
                ] {
                    if let Some(globs) = story.old.get(old) {
                        visual.insert(new.into(), globs.clone());
                    }
                }
            }
            let packs = config["packs"].clone();
            set_path(text, &["packs"], packs);
            if story.write_pack {
                let mut paths = config["signals"]["trust-root-change"]["paths"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                if !paths.contains(&json!(TRUST_ROOT)) {
                    paths.push(json!(TRUST_ROOT));
                }
                set_path(
                    text,
                    &["signals", "trust-root-change", "paths"],
                    json!(paths),
                );
            }
            changed.push("packs.storybook");
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_command_line_becomes_argv_and_env_or_is_refused() {
        // (name, the old line, the object, or a part of the refusal)
        let rows: &[(&str, &str, Result<Value, &str>)] = &[
            (
                "plain",
                "npm run build-storybook",
                Ok(json!({"argv": ["npm", "run", "build-storybook"]})),
            ),
            (
                "leading assignments",
                "MODE=test NODE_ENV=\"a b\" npm run sb:test",
                Ok(
                    json!({"argv": ["npm", "run", "sb:test"], "env": {"MODE": "test", "NODE_ENV": "a b"}}),
                ),
            ),
            (
                "quotes keep words together",
                "node 'my script.js' \"--flag=x y\"",
                Ok(json!({"argv": ["node", "my script.js", "--flag=x y"]})),
            ),
            (
                "a path inside the repository",
                "./tools/build.sh --fast",
                Ok(json!({"argv": ["./tools/build.sh", "--fast"]})),
            ),
            (
                "an assignment after the program is an argument",
                "npm run x MODE=test",
                Ok(json!({"argv": ["npm", "run", "x", "MODE=test"]})),
            ),
            ("a chain", "npm run a && npm run b", Err("`&`")),
            ("a pipe", "npm run a | tee log", Err("`|`")),
            ("a substitution", "npm run a $(pwd)", Err("`$`")),
            ("a variable in quotes", "npm run a \"$HOME\"", Err("`$`")),
            ("a glob", "npm run a src/*.ts", Err("`*`")),
            ("a redirect", "npm run a > out.txt", Err("`>`")),
            ("an open quote", "npm run 'a", Err("never closes")),
            ("no program", "MODE=test", Err("no program")),
            (
                "an absolute program",
                "/usr/bin/env npm",
                Err("not a plain program"),
            ),
            (
                "a program outside",
                "../tools/build.sh",
                Err("not a plain program"),
            ),
        ];
        for (name, line, expected) in rows {
            match (command_object(line), expected) {
                (Ok(got), Ok(want)) => assert_eq!(&got, want, "{name}"),
                (Err(got), Err(part)) => assert!(got.contains(part), "{name}: {got}"),
                (got, want) => panic!("{name}: {got:?} against {want:?}"),
            }
        }
    }
}
