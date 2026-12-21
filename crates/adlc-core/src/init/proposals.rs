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

#[derive(Default)]
pub(super) struct Proposals {
    pub lines: Vec<String>,
    sensitive: Option<Vec<String>>,
    judge_paths: Option<Vec<String>>,
    story_build: Option<String>,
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

    let storybook = top.join(".storybook");
    let detected = fs::symlink_metadata(storybook).is_ok_and(|meta| meta.file_type().is_dir());
    let enabled = config["packs"]["use"]
        .as_array()
        .is_some_and(|packs| packs.iter().any(|pack| pack == "storybook"));
    if detected && !enabled {
        let build = super::read_package(top)
            .and_then(|package| {
                package["scripts"]["build-storybook"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
            })
            .map(|_| {
                format!(
                    "{} run build-storybook",
                    adlc_packs::static_commands::package_manager(top)
                )
            });
        let instruction = match &build {
            Some(command) => format!("set packs.storybook.build to {}", json!(command)),
            None => "set packs.storybook.build to your story build command".into(),
        };
        found.story_build = build;
        lines.push(format!("proposal: Storybook found (.storybook/); add storybook to packs.use without removing other packs and {instruction} (review and apply; not written)"));
    }
    found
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
    /// Apply only the proposals shown to the owner, to the config text built by init.
    pub fn apply(&self, text: &mut String) -> Vec<&'static str> {
        let mut changed = Vec::new();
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
        if let Some(command) = &self.story_build {
            let config: Value = serde_json::from_str(text).expect("validated JSON");
            let mut packs = config["packs"]["use"]
                .as_array()
                .expect("init adds packs.use")
                .clone();
            packs.push(json!("storybook"));
            set_path(text, &["packs", "use"], json!(packs));
            set_path(text, &["packs", "storybook", "build"], json!(command));
            changed.push("packs.storybook");
        }
        changed
    }
}
