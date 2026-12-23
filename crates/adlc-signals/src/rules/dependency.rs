//! Version-only dependency changes: lockfiles, and version strings in dependency manifests.
use crate::{FileChange, Status};
use serde_json::Value;

pub(super) const LOCKFILES: &[&str] = &[
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    "yarn.lock",
];
const PACKAGE_MAPS: &[&str] = &[
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];
/// Maps that pin the versions of dependencies that are already in the tree. An entry can come or
/// go: it changes which version is used, not which packages the code calls.
const PIN_MAPS: &[&str] = &["resolutions", "overrides"];
/// Top-level sections of `pnpm-workspace.yaml` that hold versions: the version catalogs, whose
/// keys must stay, and the overrides, whose entries can come or go.
const WORKSPACE_CATALOGS: &[&str] = &["catalog", "catalogs"];
const WORKSPACE_PINS: &[&str] = &["overrides"];
const CARGO_TABLES: &[&str] = &["dependencies", "dev-dependencies", "build-dependencies"];

/// True when the file only changes which versions of dependencies are used.
pub(super) fn version_only(file: &FileChange) -> bool {
    if file.binary || file.mode_changed || file.symlink_changed {
        return false;
    }
    let name = file.path.rsplit('/').next().unwrap_or(&file.path);
    if LOCKFILES.contains(&name) {
        return matches!(
            file.status,
            Status::Added | Status::Modified | Status::Deleted
        );
    }
    let (Status::Modified, Some(old), Some(new)) = (&file.status, &file.old, &file.new) else {
        return false;
    };
    match name {
        "package.json" => package_json(old, new),
        "Cargo.toml" => cargo_toml(old, new),
        "pnpm-workspace.yaml" => pnpm_workspace(old, new),
        _ => false,
    }
}

/// Only string values inside the dependency maps differ, and their keys stay the same. Entries of
/// the pin maps (`resolutions`, `overrides` and `pnpm.overrides`) can also come or go. The version
/// of `packageManager` and the string values of `engines` count as versions too.
fn package_json(old: &str, new: &str) -> bool {
    let (Ok(old), Ok(new)) = (
        serde_json::from_str::<Value>(old),
        serde_json::from_str::<Value>(new),
    ) else {
        return false;
    };
    old != new && blank_package(old) == blank_package(new)
}
fn blank_package(mut value: Value) -> Value {
    if let Some(root) = value.as_object_mut() {
        for key in PACKAGE_MAPS {
            if let Some(map) = root.get_mut(*key) {
                blank_strings(map);
            }
        }
        for key in PIN_MAPS {
            drop_pins(root, key);
        }
        if let Some(pnpm) = root.get_mut("pnpm").and_then(Value::as_object_mut) {
            drop_pins(pnpm, "overrides");
            if pnpm.is_empty() {
                root.remove("pnpm");
            }
        }
        if let Some(engines) = root.get_mut("engines").and_then(Value::as_object_mut) {
            for version in engines.values_mut() {
                if version.is_string() {
                    blank_strings(version);
                }
            }
        }
        if let Some(Value::String(manager)) = root.get_mut("packageManager") {
            // `pnpm@9.1.0` keeps `pnpm@`. Without a tool name before the `@`, the text stays whole.
            if let Some(at) = manager.find('@').filter(|at| *at > 0) {
                manager.truncate(at + 1);
            }
        }
    }
    value
}
/// Removes a pin map whose values are all strings or maps of strings, so that its entries can
/// come or go. Any other value stays, and a change to it still shows.
fn drop_pins(map: &mut serde_json::Map<String, Value>, key: &str) {
    fn pins(value: &Value) -> bool {
        match value {
            Value::String(_) => true,
            Value::Object(map) => map.values().all(pins),
            _ => false,
        }
    }
    if map
        .get(key)
        .is_some_and(|value| value.is_object() && pins(value))
    {
        map.remove(key);
    }
}
fn blank_strings(value: &mut Value) {
    match value {
        Value::Object(map) => map.values_mut().for_each(blank_strings),
        Value::String(text) => text.clear(),
        _ => {}
    }
}

/// Only versions in the pnpm catalogs and overrides differ. Each other top-level section stays
/// byte for byte. A catalog keeps its lines and keys, and only their values change. An overrides
/// section is a flat map of `name: version` lines, and its entries can come or go. A changed
/// comment in a catalog, a flow map (`{...}`), an anchor or a block value makes the file count as
/// code.
fn pnpm_workspace(old: &str, new: &str) -> bool {
    let (Some(old), Some(new)) = (yaml_sections(old), yaml_sections(new)) else {
        return false;
    };
    let others = |sections: &[(String, Vec<&str>)]| -> Vec<(String, Vec<String>)> {
        sections
            .iter()
            .filter(|(key, _)| !WORKSPACE_CATALOGS.contains(&key.as_str()))
            .filter(|(key, _)| !WORKSPACE_PINS.contains(&key.as_str()))
            .map(|(key, lines)| (key.clone(), lines.iter().map(|l| l.to_string()).collect()))
            .collect()
    };
    if old == new || others(&old) != others(&new) {
        return false;
    }
    let section = |sections: &[(String, Vec<&'_ str>)], key: &str| -> Option<Vec<String>> {
        sections
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, lines)| lines.iter().map(|l| l.to_string()).collect())
    };
    let catalogs_ok =
        WORKSPACE_CATALOGS
            .iter()
            .all(|key| match (section(&old, key), section(&new, key)) {
                (None, None) => true,
                (Some(a), Some(b)) => a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| {
                    a == b
                        || matches!(
                            (yaml_entry(a), yaml_entry(b)),
                            (Some(a), Some(b)) if a.0 == b.0 && !a.1.is_empty() && !b.1.is_empty()
                        )
                }),
                _ => false,
            });
    let pins_ok = WORKSPACE_PINS.iter().all(|key| {
        [section(&old, key), section(&new, key)]
            .into_iter()
            .flatten()
            .all(|lines| flat_pins(&lines))
    });
    catalogs_ok && pins_ok
}
/// The top-level sections of a block YAML file, in order: each key with its lines, the key line
/// first. `None` when the file uses a construct that this reader does not follow: a document
/// marker, a top-level line that is not `key:`, or a tab in the indentation.
fn yaml_sections(text: &str) -> Option<Vec<(String, Vec<&str>)>> {
    let mut sections: Vec<(String, Vec<&str>)> = vec![];
    for line in text.lines() {
        let body = line.trim_start_matches(' ');
        if body.starts_with('\t') {
            return None;
        }
        let top = body.len() == line.len() && !body.is_empty() && !body.starts_with('#');
        if top {
            if body.starts_with("---") || body.starts_with("...") || body.starts_with('-') {
                return None;
            }
            let (key, _) = yaml_entry(line)?;
            sections.push((key, vec![line]));
        } else if let Some((_, lines)) = sections.last_mut() {
            lines.push(line);
        } else if !body.is_empty() && !body.starts_with('#') {
            return None;
        }
    }
    // A blank line between two sections belongs to neither.
    for (_, lines) in &mut sections {
        while lines.last().is_some_and(|line| line.trim().is_empty()) {
            lines.pop();
        }
    }
    Some(sections)
}
/// A `key: value` line, split into the key (with its indentation) and the plain value. `None` for
/// a comment, a list item, a flow map or list, an anchor, an alias, a tag or a block value.
fn yaml_entry(line: &str) -> Option<(String, String)> {
    let body = line.trim_start_matches(' ');
    let indent = line.len() - body.len();
    if body.is_empty() || body.starts_with(['#', '-', '{', '[', '&', '*', '!', '?']) {
        return None;
    }
    let (key, rest) = match body.as_bytes()[0] {
        quote @ (b'"' | b'\'') => {
            let end = body[1..].find(quote as char)? + 1;
            (&body[..=end], body[end + 1..].strip_prefix(':')?)
        }
        _ => body.split_once(':')?,
    };
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    let value = rest.trim();
    if value.contains(" #")
        || value.starts_with(['#', '{', '[', '&', '*', '!', '|', '>'])
        || value.contains(": ")
    {
        return None;
    }
    Some((
        format!("{}{}", " ".repeat(indent), key.trim_end()),
        value.into(),
    ))
}
/// An overrides section: the key line with no value, then `name: version` lines at one indent.
fn flat_pins(lines: &[String]) -> bool {
    let Some((head, entries)) = lines.split_first() else {
        return false;
    };
    if yaml_entry(head).is_none_or(|(_, value)| !value.is_empty()) {
        return false;
    }
    let mut indent = None;
    entries
        .iter()
        .filter(|line| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .all(|line| {
            let width = line.len() - line.trim_start_matches(' ').len();
            width > 0
                && *indent.get_or_insert(width) == width
                && yaml_entry(line).is_some_and(|(_, value)| !value.is_empty())
        })
}

/// Only `version` strings, or `name = "<version>"` lines, inside dependency tables differ.
fn cargo_toml(old: &str, new: &str) -> bool {
    let old: Vec<_> = old.lines().collect();
    let new: Vec<_> = new.lines().collect();
    if old.len() != new.len() {
        return false;
    }
    let mut table = None;
    let mut changed = false;
    for (a, b) in old.iter().zip(&new) {
        if let Some(header) = header(a) {
            if a != b {
                return false;
            }
            table = Some(header);
            continue;
        }
        if a == b {
            continue;
        }
        let Some(kind) = table.as_deref().and_then(dependency_table) else {
            return false;
        };
        let (Some(a), Some(b)) = (version_mask(a, kind), version_mask(b, kind)) else {
            return false;
        };
        if a != b {
            return false;
        }
        changed = true;
    }
    changed
}
pub(super) fn header(line: &str) -> Option<String> {
    let line = line.trim();
    let inner = line.strip_prefix('[')?;
    let inner = inner.strip_prefix('[').unwrap_or(inner);
    let end = inner.find(']')?;
    Some(
        inner[..end]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect(),
    )
}
#[derive(Clone, Copy)]
enum Table {
    /// `[dependencies]`: each key names a dependency.
    List,
    /// `[dependencies.serde]`: each key is a field of one dependency.
    One,
}
fn dependency_table(name: &str) -> Option<Table> {
    let name = name.strip_prefix("workspace.").unwrap_or(name);
    let name = match name.strip_prefix("target.") {
        // `target.'cfg(unix)'.dependencies` or `target.wasm32-unknown-unknown.dependencies`.
        Some(rest) => match rest.rsplit_once(['\'', '"']) {
            Some((_, rest)) => rest.strip_prefix('.')?,
            None => rest.split_once('.')?.1,
        },
        None => name,
    };
    if CARGO_TABLES.contains(&name) {
        return Some(Table::List);
    }
    let (table, crate_name) = name.split_once('.')?;
    (CARGO_TABLES.contains(&table) && !crate_name.is_empty() && !crate_name.contains('.'))
        .then_some(Table::One)
}
/// The line with each version string emptied. Other strings and comments stay as written, so
/// a change to them still shows. `None` when a string does not end on the line.
fn version_mask(line: &str, table: Table) -> Option<String> {
    let mut out = String::new();
    let mut rest = line;
    let mut first = true;
    while let Some(start) = rest.find(['"', '\'', '#']) {
        let quote = rest.as_bytes()[start] as char;
        out.push_str(&rest[..start]);
        if quote == '#' {
            out.push_str(&rest[start..]);
            return Some(out);
        }
        let body = &rest[start + 1..];
        let end = string_end(body, quote)?;
        let key = out
            .trim_end()
            .strip_suffix('=')
            .map(|key| key.trim_end().rsplit(['{', ',', ' ']).next().unwrap_or(""));
        let version = key == Some("version")
            || (first && matches!(table, Table::List) && is_simple_entry(&out));
        out.push(quote);
        if !version {
            out.push_str(&body[..end]);
        }
        out.push(quote);
        rest = &body[end + 1..];
        first = false;
    }
    out.push_str(rest);
    Some(out)
}
/// `name = ` at the start of the line, with nothing else before the string.
fn is_simple_entry(prefix: &str) -> bool {
    let Some(key) = prefix.trim().strip_suffix('=') else {
        return false;
    };
    let key = key.trim();
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}
fn string_end(body: &str, quote: char) -> Option<usize> {
    let mut escape = false;
    for (index, c) in body.char_indices() {
        if quote == '"' && escape {
            escape = false;
        } else if quote == '"' && c == '\\' {
            escape = true;
        } else if c == quote {
            return Some(index);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modified(path: &str, old: &str, new: &str) -> FileChange {
        FileChange {
            path: path.into(),
            status: Status::Modified,
            old: Some(old.into()),
            new: Some(new.into()),
            binary: false,
            mode_changed: false,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated: false,
            same_bytes: false,
        }
    }

    #[test]
    fn cargo_versions_count_and_other_strings_do_not() {
        let base = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1.0.1\"\nclap = { version = \"4.0\", features = [\"derive\"] }\n\n[dependencies.regex]\nversion = \"1.9\"\n\n[target.'cfg(unix)'.dev-dependencies]\nlibc = \"0.2.1\"\n";
        for (from, to) in [
            ("serde = \"1.0.1\"", "serde = \"1.0.2\""),
            ("version = \"4.0\"", "version = \"4.5\""),
            ("version = \"1.9\"", "version = \"1.10\""),
            ("libc = \"0.2.1\"", "libc = \"0.2.9\""),
        ] {
            let new = base.replacen(from, to, 1);
            assert!(version_only(&modified("Cargo.toml", base, &new)), "{to}");
        }
        for (from, to) in [
            ("version = \"0.1.0\"", "version = \"0.2.0\""),
            ("[\"derive\"]", "[\"std\"]"),
            ("serde = \"1.0.1\"", "serde = \"1.0.1\" # pinned"),
            ("serde = \"1.0.1\"", "serde = { path = \"../serde\" }"),
            ("[dependencies.regex]", "[dependencies.fancy]"),
        ] {
            let new = base.replacen(from, to, 1);
            assert!(!version_only(&modified("Cargo.toml", base, &new)), "{to}");
        }
        let added = base.replacen("serde = \"1.0.1\"", "serde = \"1.0.1\"\nlog = \"0.4\"", 1);
        assert!(!version_only(&modified("Cargo.toml", base, &added)));
        assert!(!version_only(&modified("Cargo.toml", base, base)));
    }

    #[test]
    fn package_versions_count_and_other_fields_do_not() {
        let base = r#"{"name":"app","version":"1.0.0","scripts":{"test":"vitest run"},"dependencies":{"vite":"7.3.6"},"pnpm":{"overrides":{"esbuild":"0.25.0"}}}"#;
        for new in [
            base.replace("7.3.6", "8.0.0"),
            base.replace("0.25.0", "0.25.1"),
            // An override pins a package that is already in the tree, so entries can come or go.
            base.replace(
                r#""esbuild":"0.25.0""#,
                r#""esbuild":"0.25.0","vite>rollup":"4.22.4""#,
            ),
            base.replace(r#","pnpm":{"overrides":{"esbuild":"0.25.0"}}"#, ""),
            base.replace(
                r#""pnpm":"#,
                r#""overrides":{"qs":{"side-channel":"1.1.0"}},"pnpm":"#,
            ),
            base.replace(
                r#""pnpm":"#,
                r#""resolutions":{"**/minimist":"1.2.8"},"pnpm":"#,
            ),
        ] {
            assert!(
                version_only(&modified("web/package.json", base, &new)),
                "{new}"
            );
        }
        for new in [
            base.replace("1.0.0", "1.0.1"),
            base.replace("vitest run", "vitest"),
            base.replace(r#""vite":"7.3.6""#, r#""vite":"7.3.6","left-pad":"1.3.0""#),
            base.replace(r#""name":"app","#, r#""name":"app", "#),
            base.replace(r#""esbuild":"0.25.0""#, r#""esbuild":false"#),
            base.replace(
                r#""overrides":{"esbuild":"0.25.0"}"#,
                r#""overrides":{},"onlyBuiltDependencies":["esbuild"]"#,
            ),
            "not json".into(),
        ] {
            assert!(
                !version_only(&modified("package.json", base, &new)),
                "{new}"
            );
        }
    }

    #[test]
    fn package_manager_and_engines_versions_count_and_names_do_not() {
        let base = r#"{"name":"app","packageManager":"pnpm@9.1.0","engines":{"node":">=20.1.0","pnpm":"9.x"}}"#;
        for new in [
            base.replace("pnpm@9.1.0", "pnpm@9.2.0+sha512.abc"),
            base.replace(">=20.1.0", ">=22"),
            base.replace("9.x", "10.x"),
        ] {
            assert!(version_only(&modified("package.json", base, &new)), "{new}");
        }
        for new in [
            base.replace("pnpm@9.1.0", "yarn@9.1.0"),
            base.replace("pnpm@9.1.0", "pnpm"),
            base.replace(r#""node":">=20.1.0""#, r#""bun":">=20.1.0""#),
            base.replace(r#""pnpm":"9.x""#, r#""pnpm":"9.x","npm":"10""#),
            base.replace(r#""packageManager":"pnpm@9.1.0","#, ""),
            base.replace(r#""name":"app""#, r#""name":"other""#),
            base.replace(r#""node":">=20.1.0""#, r#""node":{"min":"20"}"#),
        ] {
            assert!(
                !version_only(&modified("package.json", base, &new)),
                "{new}"
            );
        }
        let bare = r#"{"packageManager":"pnpm"}"#;
        let other = r#"{"packageManager":"yarn"}"#;
        assert!(!version_only(&modified("package.json", bare, other)));
        let at_start = r#"{"packageManager":"@9.1.0"}"#;
        let at_start_new = r#"{"packageManager":"@9.2.0"}"#;
        assert!(!version_only(&modified(
            "package.json",
            at_start,
            at_start_new
        )));
    }

    #[test]
    fn lockfiles_count_unless_renamed_or_binary() {
        let mut lock = modified("sub/pnpm-lock.yaml", "a: 1\n", "a: 2\n");
        assert!(version_only(&lock));
        lock.status = Status::Deleted;
        assert!(version_only(&lock));
        lock.status = Status::Renamed {
            from: "pnpm-lock.yaml".into(),
        };
        assert!(!version_only(&lock));
        let mut binary = modified("yarn.lock", "a", "b");
        binary.binary = true;
        assert!(!version_only(&binary));
        assert!(!version_only(&modified("pnpm-lock.yml", "a", "b")));
    }

    #[test]
    fn dependency_only_needs_every_file_to_change_only_versions() {
        let diff = |files: Vec<FileChange>| crate::Diff {
            files,
            base_links: vec![],
            base_rule_imports: vec![],
            base_paths: None,
            generated_rename_sources: Default::default(),
        };
        let lock = modified("Cargo.lock", "a = 1\n", "a = 2\n");
        assert!(crate::dependency_only(&diff(vec![lock.clone()])));
        assert!(!crate::dependency_only(&diff(vec![])));
        let code = modified("src/lib.rs", "fn a() {}\n", "fn b() {}\n");
        assert!(!crate::dependency_only(&diff(vec![lock.clone(), code])));
        let run_data = modified(".adlc/changes/T-1/ticket.json", "{}", "{\"a\":1}");
        assert!(!crate::dependency_only(&diff(vec![lock, run_data])));
    }
}
