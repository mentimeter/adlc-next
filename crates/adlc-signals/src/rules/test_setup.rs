//! `test-setup-change`: a change to what decides whether and how the tests run (contract §5).
//! The rule only adds review. When it cannot read a file, it raises the signal.
use crate::{Diff, FileChange, Status};
use serde_json::Value;

/// A Cargo config file is one of these names inside a `.cargo` folder, at any level.
const CARGO_CONFIGS: &[&str] = &["config.toml", "config"];
/// A test runner config file has a name that starts with one of these.
const RUNNER_CONFIGS: &[&str] = &[
    "vitest.config.",
    "vitest.workspace.",
    "jest.config.",
    "playwright.config.",
    "cypress.config.",
];
/// The `package.json` keys that hold the test runner's settings and the scripts.
const PACKAGE_KEYS: &[&str] = &["scripts", "jest", "vitest"];
/// Cargo target tables whose `test` and `harness` keys decide whether the target's tests run.
const CARGO_TARGETS: &[&str] = &["lib", "bin", "example", "bench"];
const CARGO_TARGET_KEYS: &[&str] = &["test", "harness"];
const CARGO_WORKSPACE_KEYS: &[&str] = &["members", "exclude", "default-members"];

/// Why `file` changes the test setup, if it does.
pub(super) fn reason(diff: &Diff, file: &FileChange) -> Option<String> {
    // A mode change alone keeps each setting and each module line.
    if file.status == Status::ModeOnly {
        return None;
    }
    let paths = std::iter::once(file.path.as_str()).chain(file.status.renamed_from());
    for path in paths.filter(|path| !super::ignored(path)) {
        let (folder, name) = split(path);
        let name = name.to_ascii_lowercase();
        let in_cargo_folder = split(folder).1.eq_ignore_ascii_case(".cargo");
        if in_cargo_folder && CARGO_CONFIGS.contains(&name.as_str()) {
            return Some(format!("{path} is a Cargo config file."));
        }
        if runner_config(path) {
            return Some(format!("{path} is a test runner config file."));
        }
        if name == "cargo.toml" && manifest_changed(file, cargo_view) {
            return Some(format!(
                "{path} changes a test target setting or the workspace member lists."
            ));
        }
        if name == "package.json" && manifest_changed(file, package_view) {
            return Some(format!(
                "{path} changes `scripts`, `jest` or `vitest` in a package manifest."
            ));
        }
    }
    let name = module_line(diff, file)?;
    let path = file.status.renamed_from().unwrap_or(&file.path);
    Some(format!(
        "{path} changes or removes the line `mod {name};`, which pulls in a test file or a file that the change writes."
    ))
}

/// The folder and the file name of a path. A root file has the folder `""`.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// Whether the name is a test runner config, at any level.
pub(super) fn runner_config(path: &str) -> bool {
    let name = split(path).1.to_ascii_lowercase();
    RUNNER_CONFIGS
        .iter()
        .any(|prefix| name.len() > prefix.len() && name.starts_with(prefix))
}

/// Whether the path can hold settings that decide which tests run.
pub(super) fn config_path(path: &str) -> bool {
    let (folder, name) = split(path);
    runner_config(path)
        || name.eq_ignore_ascii_case("package.json")
        || name.eq_ignore_ascii_case("cargo.toml")
        || (split(folder).1.eq_ignore_ascii_case(".cargo")
            && CARGO_CONFIGS
                .iter()
                .any(|config| name.eq_ignore_ascii_case(config)))
}

/// The part of a manifest that the rule compares. `None` when the text cannot be read.
type View = fn(&str) -> Option<Vec<String>>;

/// Whether the change touches the compared part of a manifest. A manifest that goes away, moves
/// or cannot be read counts. A new manifest counts when it holds a compared setting.
fn manifest_changed(file: &FileChange, view: View) -> bool {
    if file.binary || file.symlink_changed || file.old_link || file.new_link {
        return true;
    }
    match (&file.status, &file.old, &file.new) {
        (Status::Added, _, Some(new)) => view(new).is_none_or(|view| !view.is_empty()),
        (Status::Modified, Some(old), Some(new)) => match (view(old), view(new)) {
            (Some(old), Some(new)) => old != new,
            _ => old != new,
        },
        _ => true,
    }
}

/// The `scripts`, `jest` and `vitest` values of a `package.json`.
fn package_view(text: &str) -> Option<Vec<String>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let root = value.as_object()?;
    Some(
        PACKAGE_KEYS
            .iter()
            .filter_map(|key| Some(format!("{key}={}", root.get(*key)?)))
            .collect(),
    )
}

/// The lines of a `Cargo.toml` that set test targets and workspace members, each with its table.
/// Other lines, such as dependency versions, are left out.
fn cargo_view(text: &str) -> Option<Vec<String>> {
    // A multi-line string can hold any text, so the line reader cannot split such a file.
    if text.contains("\"\"\"") || text.contains("'''") {
        return None;
    }
    let mut view = vec![];
    let mut table = String::new();
    // A table name with its place among the tables of that name, so the second `[[bin]]`
    // differs from the first.
    let mut place = String::new();
    let mut headers: Vec<String> = vec![];
    let mut depth = 0i32;
    let mut keeping = false;
    for line in text.lines().map(str::trim) {
        if depth > 0 {
            if keeping {
                view.push(squash(line));
            }
            depth += nesting(line);
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[')
            && let Some(header) = super::dependency::header(line)
        {
            table = unquote(&header);
            headers.push(table.clone());
            let nth = headers.iter().filter(|seen| **seen == table).count();
            place = format!("{table}#{nth}");
            // Each `[[test]]` header counts, so a new or removed test target shows.
            if table.split('.').next() == Some("test") {
                view.push(squash(line));
            }
            continue;
        }
        let key = unquote(&squash(line.split('=').next().unwrap_or(line)));
        let full = if table.is_empty() {
            key
        } else {
            format!("{table}.{key}")
        };
        keeping = kept(&full);
        if keeping {
            view.push(format!("{place}|{}", squash(line)));
        }
        depth = nesting(line).max(0);
    }
    Some(view)
}

/// Whether a dotted key, such as `lib.test` or `workspace.members`, is a compared setting.
/// A table that is written on one line, such as `lib = { test = false }`, counts whole.
fn kept(key: &str) -> bool {
    let mut parts = key.split('.');
    let (Some(table), field) = (parts.next(), parts.next()) else {
        return false;
    };
    let field_in = |keys: &[&str]| field.is_none_or(|field| keys.contains(&field));
    match table {
        "test" => true,
        "package" => field_in(&["autotests"]),
        "workspace" => field_in(CARGO_WORKSPACE_KEYS),
        table if CARGO_TARGETS.contains(&table) => field_in(CARGO_TARGET_KEYS),
        _ => false,
    }
}

fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn unquote(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '"' | '\'')).collect()
}

/// How many more brackets the line opens than it closes, outside strings and comments.
fn nesting(line: &str) -> i32 {
    let mut depth = 0;
    let mut quote = None;
    let mut escape = false;
    for c in line.chars() {
        match quote {
            Some('"') if escape => escape = false,
            Some('"') if c == '\\' => escape = true,
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '#' => break,
                '[' | '{' | '(' => depth += 1,
                ']' | '}' | ')' => depth -= 1,
                _ => {}
            },
        }
    }
    depth
}

/// A `mod <name>;` line of a Rust file, with the attributes above it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ModLine {
    name: String,
    attributes: String,
}

/// The module lines of Rust source text: each `mod <name>;` item at the top level of the file.
/// Visibility, whitespace and comments do not count.
///
/// The rule reads the text without comments and without the text of strings and characters. A
/// line inside a block comment, a multi-line string, a block such as `mod off { … }` or the
/// brackets of a macro call is no module line of the file. So such a line, when it replaces a
/// real one, counts as a removed line.
fn mod_lines(text: &str) -> Vec<ModLine> {
    let code = code_only(text);
    let bytes = code.as_bytes();
    let mut lines = vec![];
    let mut attributes = String::new();
    // The bracket depth, and where the current top-level item starts.
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    let mut at = 0;
    while at < bytes.len() {
        let c = bytes[at];
        if depth > 0 {
            match c {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    // A block ends the item it belongs to, such as `mod off { … }`.
                    if depth == 0 && c == b'}' {
                        start = None;
                        attributes.clear();
                    }
                }
                _ => {}
            }
            at += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        if start.is_none() && (code[at..].starts_with("#[") || code[at..].starts_with("#![")) {
            let open = at + code[at..].find('[').unwrap_or(0);
            let end = closing(bytes, open).unwrap_or(bytes.len() - 1);
            // An inner attribute is about the file, not about the next item.
            if bytes[at + 1] == b'[' {
                attributes.push_str(&squash(&text[at..=end]));
            }
            at = end + 1;
            continue;
        }
        let item = *start.get_or_insert(at);
        match c {
            b';' => {
                if let Some(name) = declared(code[item..at + 1].trim()) {
                    lines.push(ModLine {
                        name: name.into(),
                        attributes: std::mem::take(&mut attributes),
                    });
                }
                attributes.clear();
                start = None;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                attributes.clear();
                start = None;
            }
            _ => {}
        }
        at += 1;
    }
    lines
}

/// The index of the bracket that closes the bracket at `open`, in text without comments and
/// strings.
fn closing(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (index, c) in bytes.iter().enumerate().skip(open) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// The Rust text `text` with each comment and the text of each string or character literal
/// replaced by spaces. The quotes of a literal stay, and so do line breaks and byte positions.
/// A comment or a literal that does not end runs to the end of the text.
fn code_only(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let blank = |out: &mut Vec<u8>, range: std::ops::Range<usize>| {
        for b in &mut out[range] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    };
    let mut at = 0;
    while at < bytes.len() {
        let rest = &bytes[at..];
        if rest.starts_with(b"//") {
            let end = rest
                .iter()
                .position(|&b| b == b'\n')
                .map_or(bytes.len(), |n| at + n);
            blank(&mut out, at..end);
            at = end;
        } else if rest.starts_with(b"/*") {
            // Block comments nest.
            let mut depth = 0usize;
            let mut end = at;
            while end < bytes.len() {
                if bytes[end..].starts_with(b"/*") {
                    depth += 1;
                    end += 2;
                } else if bytes[end..].starts_with(b"*/") {
                    depth -= 1;
                    end += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    end += 1;
                }
            }
            let end = end.min(bytes.len());
            blank(&mut out, at..end);
            at = end;
        } else if bytes[at] == b'r'
            && (at == 0
                || !word(bytes[at - 1])
                || (bytes[at - 1] == b'b' && (at < 2 || !word(bytes[at - 2]))))
            && let Some(hashes) = rest[1..].iter().position(|&b| b != b'#')
            && rest.get(1 + hashes) == Some(&b'"')
        {
            // A raw string: `r"…"`, `r#"…"#` and so on.
            let close: Vec<u8> = std::iter::once(b'"')
                .chain(std::iter::repeat_n(b'#', hashes))
                .collect();
            let start = at + hashes + 2;
            let end = bytes[start..]
                .windows(close.len())
                .position(|window| window == close.as_slice())
                .map_or(bytes.len(), |n| start + n);
            blank(&mut out, start..end);
            at = (end + close.len()).min(bytes.len());
        } else if bytes[at] == b'"' {
            let mut end = at + 1;
            while end < bytes.len() && bytes[end] != b'"' {
                end += if bytes[end] == b'\\' { 2 } else { 1 };
            }
            let end = end.min(bytes.len());
            blank(&mut out, at + 1..end);
            at = end + 1;
        } else if bytes[at] == b'\'' {
            // A character literal, not a lifetime or a label: an escape, or one character and
            // then a quote.
            let after = &text[at + 1..];
            let mut chars = after.char_indices();
            let literal = match chars.next() {
                Some((_, '\\')) => after
                    .char_indices()
                    .skip(2)
                    .find(|(_, c)| *c == '\'')
                    .map(|(n, _)| at + 1 + n),
                Some((_, c)) if c != '\'' && c != '\n' => chars
                    .next()
                    .filter(|(_, next)| *next == '\'')
                    .map(|(n, _)| at + 1 + n),
                _ => None,
            };
            match literal {
                Some(end) => {
                    blank(&mut out, at + 1..end);
                    at = end + 1;
                }
                None => at += 1,
            }
        } else {
            at += 1;
        }
    }
    // Only whole characters inside comments and literals became spaces, byte by byte, so the
    // text stays UTF-8.
    String::from_utf8(out).unwrap_or_default()
}

/// The name in `mod <name>;`, after an optional visibility.
fn declared(line: &str) -> Option<&str> {
    let mut rest = line;
    if let Some(after) = rest.strip_prefix("pub") {
        rest = after.trim_start();
        if rest.starts_with('(') {
            rest = rest[rest.find(')')? + 1..].trim_start();
        } else if after.len() == rest.len() {
            return None;
        }
    }
    let after = rest.strip_prefix("mod")?;
    let rest = after.trim_start();
    if after.len() == rest.len() {
        return None;
    }
    let (name, _) = rest.split_once(';')?;
    let name = name.trim_end();
    let ident = |c: char| c.is_alphanumeric() || c == '_' || c == '#';
    (!name.is_empty() && name.chars().all(ident)).then_some(name)
}

/// The value of a `#[path = "..."]` attribute in squashed attribute text.
fn path_attribute(attributes: &str) -> Option<&str> {
    let start = attributes.find("#[path=\"")? + "#[path=\"".len();
    let end = attributes[start..].find('"')?;
    Some(&attributes[start..start + end])
}

/// `folder` joined with a relative path, without `.` and `..` parts. `None` when it leaves the
/// repository.
fn join(folder: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The name of a module line that the change removes or changes, when the line pulls in a test
/// file or a file that the same diff writes. Every frozen test file of a run is such a file.
fn module_line(diff: &Diff, file: &FileChange) -> Option<String> {
    let path = file.status.renamed_from().unwrap_or(&file.path);
    let rust = split(path)
        .1
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("rs"));
    if !rust || super::ignored(path) || file.old_link {
        return None;
    }
    let old = mod_lines(file.old.as_deref()?);
    if old.is_empty() {
        return None;
    }
    let new = match (&file.new, file.new_link) {
        (Some(new), false) => mod_lines(new),
        _ => vec![],
    };
    let mut kept = new.clone();
    let gone = old
        .into_iter()
        .filter(|line| match kept.iter().position(|k| k == line) {
            Some(at) => {
                kept.swap_remove(at);
                false
            }
            None => true,
        });
    let (folder, name) = split(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    for line in gone {
        // The line's own `#[path]`, and the `#[path]` of the lines that now declare the name.
        let named = std::iter::once(&line)
            .chain(new.iter().filter(|other| other.name == line.name))
            .filter_map(|line| path_attribute(&line.attributes))
            .filter_map(|target| join(folder, target));
        // Only a crate root or a `mod.rs` keeps its modules beside it. The rule cannot tell a
        // crate root, so it reads both places.
        let module = line.name.trim_start_matches("r#");
        let beside = [module.to_string(), format!("{stem}/{module}")]
            .into_iter()
            .filter_map(|relative| join(folder, &relative));
        let mut files: Vec<String> = named.collect();
        let mut folders = vec![];
        for base in beside {
            files.push(format!("{base}.rs"));
            files.push(format!("{base}/mod.rs"));
            folders.push(format!("{base}/"));
        }
        let written = diff.files.iter().any(|other| {
            other.status != Status::Deleted
                && !super::ignored(&other.path)
                && (files.contains(&other.path)
                    || folders.iter().any(|folder| other.path.starts_with(folder)))
        });
        if written || files.iter().any(|path| test_file(path)) {
            return Some(line.name);
        }
    }
    None
}

/// A path that holds tests by common naming, or that lies in a `tests` folder.
fn test_file(path: &str) -> bool {
    super::removal::test_like(path) || path.split('/').any(|part| part == "tests")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str, old: Option<&str>, new: Option<&str>) -> FileChange {
        FileChange {
            path: path.into(),
            status: match (old, new) {
                (None, _) => Status::Added,
                (_, None) => Status::Deleted,
                _ => Status::Modified,
            },
            old: old.map(String::from),
            new: new.map(String::from),
            binary: false,
            mode_changed: false,
            symlink_changed: false,
            old_link: false,
            new_link: false,
            generated: false,
            same_bytes: false,
        }
    }

    fn raised(files: Vec<FileChange>) -> bool {
        let diff = Diff {
            files,
            base_links: vec![],
            base_rule_imports: vec![],
            base_paths: None,
            generated_rename_sources: Default::default(),
        };
        diff.files.iter().any(|file| reason(&diff, file).is_some())
    }

    const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nautotests = true\n\n[lib]\npath = \"src/lib.rs\"\n\n[dependencies]\nserde = \"1.0.1\"\ntest = \"0.1\"\n\n[[test]]\nname = \"it\"\nrequired-features = [\n  \"full\",\n]\n\n[workspace]\nmembers = [\n  \"crates/a\",\n]\nresolver = \"2\"\n";

    #[test]
    fn cargo_test_settings_count_and_other_lines_do_not() {
        for (from, to) in [
            ("autotests = true", "autotests = false"),
            (
                "path = \"src/lib.rs\"",
                "path = \"src/lib.rs\"\ntest = false",
            ),
            (
                "path = \"src/lib.rs\"",
                "path = \"src/lib.rs\"\nharness = false",
            ),
            ("name = \"it\"", "name = \"it\"\nharness = false"),
            ("name = \"it\"", "name = \"other\""),
            ("  \"full\",", "  \"full\",\n  \"never\","),
            ("  \"crates/a\",", "  \"crates/b\","),
            ("resolver = \"2\"", "exclude = [\"crates/a\"]"),
            ("resolver = \"2\"", "default-members = []"),
            (
                "[[test]]\nname = \"it\"\n",
                "[[test]]\nname = \"it\"\n\n[[test]]\nname = \"more\"\n",
            ),
            (
                "[[test]]\nname = \"it\"\nrequired-features = [\n  \"full\",\n]\n",
                "",
            ),
        ] {
            assert!(MANIFEST.contains(from), "{from}");
            let new = MANIFEST.replacen(from, to, 1);
            assert!(
                raised(vec![change("Cargo.toml", Some(MANIFEST), Some(&new))]),
                "{to}"
            );
        }
        for (from, to) in [
            ("serde = \"1.0.1\"", "serde = \"1.0.2\""),
            ("test = \"0.1\"", "test = \"0.2\""),
            ("version = \"0.1.0\"", "version = \"0.2.0\""),
            ("resolver = \"2\"", "resolver = \"3\""),
            ("path = \"src/lib.rs\"", "path = \"src/main.rs\""),
            ("serde = \"1.0.1\"", "serde = \"1.0.1\"\nlog = \"0.4\""),
            ("autotests = true", "autotests   =   true"),
        ] {
            assert!(MANIFEST.contains(from), "{from}");
            let new = MANIFEST.replacen(from, to, 1);
            assert!(
                !raised(vec![change(
                    "crates/a/Cargo.toml",
                    Some(MANIFEST),
                    Some(&new)
                )]),
                "{to}"
            );
        }
    }

    #[test]
    fn cargo_settings_written_on_one_line_count() {
        let plain = "[package]\nname = \"app\"\n";
        for first in [
            "lib = { test = false }",
            "lib.harness = false",
            "package.autotests = false",
            "workspace = { members = [] }",
            "workspace.members = []",
            "test = [{ name = \"it\", harness = false }]",
            "bin = [{ name = \"app\", test = false }]",
        ] {
            let new = format!("{first}\n{plain}");
            assert!(
                raised(vec![change("Cargo.toml", Some(plain), Some(&new))]),
                "{first}"
            );
        }
        let spaced = "[ package ]\nname = \"app\"\n\"autotests\" = false\n";
        let on = spaced.replace("false", "true");
        assert!(raised(vec![change("Cargo.toml", Some(spaced), Some(&on))]));
        let other = format!("lib.name = \"x\"\npackage.edition = \"2024\"\n{plain}");
        assert!(!raised(vec![change(
            "Cargo.toml",
            Some(plain),
            Some(&other)
        )]));
    }

    #[test]
    fn a_setting_that_moves_to_another_target_counts() {
        let old = "[[bin]]\nname = \"a\"\ntest = false\n\n[[bin]]\nname = \"b\"\n";
        let new = "[[bin]]\nname = \"a\"\n\n[[bin]]\nname = \"b\"\ntest = false\n";
        assert!(raised(vec![change("Cargo.toml", Some(old), Some(new))]));
        let more = format!("{old}\n[[bin]]\nname = \"c\"\n");
        assert!(!raised(vec![change("Cargo.toml", Some(old), Some(&more))]));
    }

    #[test]
    fn a_manifest_that_goes_away_or_cannot_be_read_counts() {
        let plain = "[package]\nname = \"app\"\n";
        assert!(!raised(vec![change("a/Cargo.toml", None, Some(plain))]));
        assert!(raised(vec![change("a/Cargo.toml", None, Some(MANIFEST))]));
        assert!(raised(vec![change("a/Cargo.toml", Some(plain), None)]));
        let mut moved = change("b/Cargo.toml", Some(plain), Some(plain));
        moved.status = Status::Renamed {
            from: "a/Cargo.toml".into(),
        };
        assert!(raised(vec![moved]));
        let mut binary = change("Cargo.toml", Some(plain), Some("[package]\nname = \"b\"\n"));
        assert!(!raised(vec![binary.clone()]));
        binary.binary = true;
        assert!(raised(vec![binary]));
        let text = "[package]\ndescription = \"\"\"\n[[test]]\n\"\"\"\n";
        let other = text.replace("[[test]]", "[[bench]]");
        assert!(raised(vec![change("Cargo.toml", Some(text), Some(&other))]));
        assert!(!raised(vec![change("Cargo.toml", Some(text), Some(text))]));
        let mut mode = change("Cargo.toml", Some(MANIFEST), Some(MANIFEST));
        mode.status = Status::ModeOnly;
        assert!(!raised(vec![mode]));
    }

    #[test]
    fn config_files_count_whole() {
        for path in [
            ".cargo/config.toml",
            "crates/a/.cargo/config",
            ".CARGO/Config.toml",
            "vitest.config.ts",
            "web/vitest.workspace.json",
            "web/jest.config.cjs",
            "web/Jest.Config.js",
        ] {
            assert!(
                raised(vec![change(path, Some("a\n"), Some("b\n"))]),
                "{path}"
            );
            assert!(raised(vec![change(path, None, Some("b\n"))]), "{path}");
            assert!(raised(vec![change(path, Some("a\n"), None)]), "{path}");
        }
        for path in [
            "cargo/config.toml",
            ".cargo/other.toml",
            "docs/.cargo/config.toml/x",
            "vitest.config",
            "jest.configuration.md",
            "src/vitest.ts",
            ".adlc/changes/RUN-1/jest.config.json",
        ] {
            assert!(
                !raised(vec![change(path, Some("a\n"), Some("b\n"))]),
                "{path}"
            );
        }
        let mut mode = change(".cargo/config.toml", Some("a\n"), Some("a\n"));
        mode.status = Status::ModeOnly;
        assert!(!raised(vec![mode]));
        let mut moved = change("web/config.ts", Some("a\n"), Some("a\n"));
        moved.status = Status::Renamed {
            from: "web/vitest.config.ts".into(),
        };
        assert!(raised(vec![moved]));
    }

    #[test]
    fn package_scripts_and_runner_keys_count_and_versions_do_not() {
        let base = r#"{"name":"app","version":"1.0.0","scripts":{"test":"vitest run"},"jest":{"testMatch":["**/*.test.js"]},"dependencies":{"vite":"7.3.6"}}"#;
        for new in [
            base.replace("vitest run", "vitest run --passWithNoTests"),
            base.replace("**/*.test.js", "**/none.js"),
            base.replace(
                r#""name":"app","#,
                r#""name":"app","vitest":{"include":[]},"#,
            ),
            base.replace(r#""scripts":{"test":"vitest run"},"#, ""),
            "not json".into(),
        ] {
            assert!(
                raised(vec![change("web/package.json", Some(base), Some(&new))]),
                "{new}"
            );
        }
        for new in [
            base.replace("7.3.6", "8.0.0"),
            base.replace("1.0.0", "1.0.1"),
            base.replace(r#""name":"app","#, r#""name":"app", "private":true,"#),
            base.replace(r#"{"test":"vitest run"}"#, r#"{ "test" : "vitest run" }"#),
        ] {
            assert!(
                !raised(vec![change("package.json", Some(base), Some(&new))]),
                "{new}"
            );
        }
        assert!(raised(vec![change("a/package.json", None, Some(base))]));
        assert!(!raised(vec![change(
            "a/package.json",
            None,
            Some(r#"{"name":"a"}"#)
        )]));
        assert!(raised(vec![change(
            "a/package.json",
            Some(r#"{"name":"a"}"#),
            None
        )]));
        assert!(!raised(vec![change("package.json", Some("{"), Some("{"))]));
    }

    #[test]
    fn reads_module_lines_with_their_attributes() {
        let text = "//! Docs.\n#[cfg(test)]\nmod tests;\npub(crate) mod a;\n#[cfg(any(\n    unix,\n    windows\n))]\n#[path = \"x/y.rs\"] pub mod b;\nmod inline {\n}\nfn f() {}\n#[allow(dead_code)]\nfn g() {}\nmod r#type; // kept\nmodern!();\npub mod\n";
        let lines: Vec<(String, String)> = mod_lines(text)
            .into_iter()
            .map(|line| (line.name, line.attributes))
            .collect();
        let expected = [
            ("tests", "#[cfg(test)]"),
            ("a", ""),
            ("b", "#[cfg(any(unix,windows))]#[path=\"x/y.rs\"]"),
            ("r#type", ""),
        ]
        .map(|(name, attributes)| (name.to_string(), attributes.to_string()));
        assert_eq!(lines, expected);
    }

    #[test]
    fn a_module_line_that_is_only_text_is_no_module_line() {
        let names = |text: &str| -> Vec<String> {
            mod_lines(text).into_iter().map(|line| line.name).collect()
        };
        for text in [
            "/*\nmod tests;\n*/\n",
            "/* outer /* inner */\nmod tests;\n*/\n",
            "#[cfg(any())]\nmod off {\n    mod tests;\n}\n",
            "drop_all! {\n    mod tests;\n}\n",
            "drop_all!(\n    struct A;\n    mod tests;\n);\n",
            "drop_all![mod tests;];\n",
            "const NOTE: &str = \"\nmod tests;\n\";\n",
            "const NOTE: &str = r#\"\"\nmod tests;\n\"#;\n",
            "fn f() {\n    mod tests;\n}\n",
            "// mod tests;\n",
        ] {
            assert!(names(text).is_empty(), "{text}");
        }
        // The code after such text still counts.
        for text in [
            "/* mod a; */ mod tests;\n",
            "const C: char = '\"';\nmod tests;\n",
            "const S: &str = \"a \\\" b\";\nmod tests;\n",
            "fn f<'a>(x: &'a str) {}\nmod tests;\n",
            "#![allow(dead_code)]\nmod tests;\n",
            "drop_all! { mod a; }\nmod tests;\n",
            "pub\n    mod /* the cases */ tests;\n",
        ] {
            assert_eq!(names(text), ["tests"], "{text}");
        }
    }

    #[test]
    fn a_module_line_that_turns_into_text_counts_as_removed() {
        let lib = "mod parse;\nmod util;\n";
        let parse = change("src/parse.rs", None, Some("#[cfg(test)]\nmod tests {}\n"));
        for new in [
            "/*\nmod parse;\n*/\nmod util;\n",
            "#[cfg(any())]\nmod off {\n    mod parse;\n}\nmod util;\n",
            "macro_rules! drop_all {\n    ($($t:tt)*) => {};\n}\ndrop_all! {\n    mod parse;\n}\nmod util;\n",
            "const NOTE: &str = \"\nmod parse;\n\";\nmod util;\n",
        ] {
            let lib = change("src/lib.rs", Some(lib), Some(new));
            assert!(raised(vec![lib, parse.clone()]), "{new}");
        }
        // A copy of the line in a comment beside the real line keeps it.
        let lib = change(
            "src/lib.rs",
            Some(lib),
            Some("/* mod parse; */\nmod parse;\nmod util;\n"),
        );
        assert!(!raised(vec![lib, parse]));
    }

    #[test]
    fn a_changed_module_line_counts_when_it_pulls_in_a_test_or_a_written_file() {
        let lib = "mod parse;\nmod util;\n";
        let parse = change("src/parse.rs", None, Some("#[cfg(test)]\nmod tests {}\n"));
        // The diff writes the module's file, as a run does for each frozen file.
        for new in [
            "#[cfg(feature = \"never\")]\nmod parse;\nmod util;\n",
            "mod util;\n",
            "#[path = \"empty.rs\"]\nmod parse;\nmod util;\n",
        ] {
            let lib = change("src/lib.rs", Some(lib), Some(new));
            assert!(raised(vec![lib.clone(), parse.clone()]), "{new}");
            assert!(!raised(vec![lib]), "{new}");
        }
        let nested = change("src/parse/tests.rs", None, Some("#[test]\nfn t() {}\n"));
        let gated = change("src/lib.rs", Some(lib), Some("mod util;\n"));
        assert!(raised(vec![gated.clone(), nested]));
        // A module of a file that is not a crate root lies in the folder of the file's name.
        let child = change("src/a/parse.rs", None, Some("fn f() {}\n"));
        let parent = change("src/a.rs", Some(lib), Some("mod util;\n"));
        assert!(raised(vec![parent, child]));
        // A deleted module file is not a file that the change writes.
        let deleted = change("src/parse.rs", Some("fn f() {}\n"), None);
        assert!(!raised(vec![gated, deleted]));
        // Order, visibility and a new line change nothing.
        for new in [
            "mod util;\nmod parse;\n",
            "pub mod parse;\npub(crate) mod util;\n",
            "mod parse;\nmod util;\nmod more;\n",
        ] {
            let lib = change("src/lib.rs", Some(lib), Some(new));
            assert!(!raised(vec![lib, parse.clone()]), "{new}");
        }
        // A test file counts without a change to it.
        for (path, old, new) in [
            ("src/lib.rs", "#[cfg(test)]\nmod tests;\n", "\n"),
            (
                "src/lib.rs",
                "#[cfg(test)]\nmod tests;\n",
                "#[cfg(any())]\nmod tests;\n",
            ),
            ("tests/it/main.rs", "mod parse;\n", "// mod parse;\n"),
            (
                "src/lib.rs",
                "#[path = \"../tests/shared.rs\"]\nmod shared;\n",
                "\n",
            ),
            (
                "src/lib.rs",
                "mod parse;\n",
                "#[path = \"../tests/empty.rs\"]\nmod parse;\n",
            ),
        ] {
            assert!(raised(vec![change(path, Some(old), Some(new))]), "{new}");
        }
        assert!(raised(vec![change(
            "tests/it/main.rs",
            Some("mod parse;\n"),
            None
        )]));
        assert!(!raised(vec![change(
            "src/main.rs",
            Some("mod parse;\n"),
            None
        )]));
        assert!(!raised(vec![change(
            "src/lib.txt",
            Some("mod tests;\n"),
            Some("\n")
        )]));
    }
}
